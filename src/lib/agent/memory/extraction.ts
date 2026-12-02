/**
 * Distil durable facts out of finished conversation turns.
 *
 * Reads the transcript from the DATABASE rather than the in-memory history:
 * compaction rewrites a long conversation into a summary at 80% context, and
 * anything it folded away would otherwise be lost to memory forever. The db
 * still holds the real turns.
 *
 * A watermark (`conversations.memory_extracted_to`) marks the highest message
 * `sort_order` already processed, so each pass only reads what is new. It is
 * advanced only after the facts are stored, which makes a killed app re-extract
 * rather than lose — dedupe makes that retry harmless.
 *
 * See `plan/archive/agentic-memory/phase-03-extraction-pipeline.md`.
 */

import { invoke } from '@tauri-apps/api/core';
import type { ConversationWithMessages } from '#lib/ipc/gen/ConversationWithMessages.ts';
import type { MemoryCursor } from '#lib/ipc/gen/MemoryCursor.ts';
import type { MemoryHit } from '#lib/ipc/gen/MemoryHit.ts';
import { runEphemeralTurn } from '#lib/agent/runEphemeralTurn.ts';
import { withInferenceSlot } from '#lib/agent/inferenceQueue.svelte.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import {
	parseSubmittedMemories,
	SUBMIT_MEMORIES_TOOL,
	type SubmittedMemory
} from '#lib/agent/tools/memory.ts';
import { memoryActive, refreshMemoryCount } from '#lib/stores/memory.svelte.ts';
import { logDebug, privateTextForLog } from '#lib/debugLog.ts';
import { dbMutate, dbQuery } from '#lib/stores/dbCall.ts';
import { typedText } from '#lib/skills/content.ts';
import {
	extractionSystemPrompt,
	extractionUserMessage
} from '#lib/agent/memory/extractionPrompt.ts';
import {
	closeMemories,
	reviewCandidates,
	type Decision,
	type ReviewItem
} from '#lib/agent/memory/dedupe.ts';
import { errMessage } from '#lib/utils/error.ts';

/**
 * Two exchanges. Below this there is rarely a durable fact, and an extraction
 * turn costs a model call on a machine that may have one inference slot.
 */
const MIN_NEW_MESSAGES = 4;

/**
 * Transcript ceiling, in characters. Roughly 6k tokens — comfortably inside
 * any context this app supports, and bounded so a long unextracted backlog
 * cannot build a prompt that overflows.
 */
const MAX_TRANSCRIPT_CHARS = 24_000;

/**
 * Cosine at or above which a candidate is the same fact as one already
 * stored. 0.90 on normalized BGE embeddings is "a paraphrase", not "related".
 */
const DEDUPE_THRESHOLD = 0.9;

/** Roles worth reading. Tool output is untrusted data, never a user statement. */
const EXTRACTABLE_ROLES = new Set(['user', 'assistant']);

export interface ExtractionResult {
	/** Facts newly written to the store. */
	added: number;
	/** Candidates that matched something already known, and bumped it instead. */
	deduped: number;
	/** Candidates that added a detail to a stored memory, which was rewritten. */
	merged?: number;
	/** Why the pass did nothing, when it did nothing. */
	skipped?: 'inactive' | 'incognito' | 'too-short' | 'no-model' | 'failed';
}

/**
 * One message as the extraction prompt sees it. `sort_order` is what advances
 * the watermark, so it travels with the text.
 */
interface TranscriptMessage {
	role: string;
	content: string;
	sortOrder: number;
}

/**
 * The new turns for a conversation, oldest first.
 *
 * Tool messages are dropped here rather than filtered in the prompt: a web
 * page or file the assistant read is untrusted text, and a document saying
 * "remember X" must never be able to write to the user's long-term memory.
 * The prompt repeats the rule, but this is the guard that holds.
 */
export function collectNewTurns(
	conversation: ConversationWithMessages,
	extractedTo: number
): TranscriptMessage[] {
	return conversation.messages
		.filter((m) => m.sort_order > extractedTo)
		.filter((m) => EXTRACTABLE_ROLES.has(m.role))
		.filter((m) => m.content.trim().length > 0)
		.map((m) => ({ role: m.role, content: m.content, sortOrder: m.sort_order }));
}

/**
 * Render the slice as a transcript, keeping the NEWEST messages when it does
 * not all fit — the recent end of a conversation is where a standing fact is
 * most likely to have been stated, and the older end will already have been
 * offered to an earlier pass.
 */
export function renderTranscript(messages: TranscriptMessage[]): string {
	const lines: string[] = [];
	let total = 0;
	for (let i = messages.length - 1; i >= 0; i--) {
		const m = messages[i];
		// A skill run with `/name` is instructions, not something the user said.
		const content = m.role === 'user' ? typedText(m.content) : m.content;
		const line = `${m.role === 'user' ? 'User' : 'Assistant'}: ${content.trim()}`;
		if (total + line.length > MAX_TRANSCRIPT_CHARS) break;
		lines.unshift(line);
		total += line.length;
	}
	return lines.join('\n\n');
}

/**
 * Run one extraction pass over a conversation's unextracted turns.
 *
 * Silent about its failures by design: this is a background nicety, and an
 * error toast for something the user never asked to happen is worse than the
 * missed facts. Everything is logged.
 */
export async function extractMemories(conversationId: string): Promise<ExtractionResult> {
	if (!memoryActive()) return { added: 0, deduped: 0, skipped: 'inactive' };

	const cursor = await dbQuery<MemoryCursor | null>({
		cmd: 'conversation_memory_cursor',
		category: 'memory',
		args: { conversationId },
		onError: 'reading the extraction cursor failed',
		ctx: { conversationId },
		fallback: null
	});
	if (!cursor) return { added: 0, deduped: 0, skipped: 'failed' };
	// Incognito, or a conversation that has since been deleted (the cursor
	// reads disabled for a row that isn't there).
	if (!cursor.memory_enabled) return { added: 0, deduped: 0, skipped: 'incognito' };

	const conversation = await dbQuery<ConversationWithMessages | null>({
		cmd: 'db_get_conversation',
		category: 'memory',
		args: { id: conversationId },
		onError: 'reading the conversation for extraction failed',
		ctx: { conversationId },
		fallback: null
	});
	if (!conversation) return { added: 0, deduped: 0, skipped: 'failed' };
	const fresh = collectNewTurns(conversation, cursor.memory_extracted_to);
	if (fresh.length < MIN_NEW_MESSAGES) return { added: 0, deduped: 0, skipped: 'too-short' };

	const highWater = Math.max(...fresh.map((m) => m.sortOrder));
	const descriptor = resolveBackendDescriptor();

	let submitted: ReturnType<typeof parseSubmittedMemories> = [];
	try {
		// Inside the slot: extraction must queue behind whatever the user is
		// actually doing. On a single-slot local server, competing with a live
		// chat turn would be felt immediately.
		await withInferenceSlot(
			{ consumer: 'memory' },
			async () =>
				await runEphemeralTurn({
					userMessage: extractionUserMessage(renderTranscript(fresh)),
					systemPrompt: extractionSystemPrompt(),
					workingDir: null,
					contextSize: descriptor.contextSize,
					visionSupported: false,
					// Nobody is watching: an extraction that stopped to ask a
					// question would park forever. Thinking adds latency without
					// improving short JSON extraction.
					interactive: false,
					thinkingEnabled: false,
					maxIterations: 2,
					toolAllowlist: [SUBMIT_MEMORIES_TOOL],
					forceFinalTool: SUBMIT_MEMORIES_TOOL,
					onToolStart: (call) => {
						if (call.name === SUBMIT_MEMORIES_TOOL) {
							submitted = parseSubmittedMemories(call.arguments);
						}
					}
				})
		);
	} catch (e) {
		logDebug('memory', 'extraction turn failed', { conversationId, error: errMessage(e) });
		return { added: 0, deduped: 0, skipped: 'failed' };
	}

	const result = await storeCandidates(submitted, conversationId);

	// Only now: a crash before this point re-reads the same turns next time,
	// which dedupe absorbs. Advancing first would lose them silently.
	// A failure here only means the same turns are read again next time.
	await dbMutate({
		cmd: 'conversation_set_memory_extracted_to',
		category: 'memory',
		args: { conversationId, sortOrder: highWater },
		onError: 'advancing the extraction watermark failed',
		ctx: { conversationId }
	});
	if (result.added > 0) void refreshMemoryCount();
	logDebug('memory', 'extraction pass complete', { conversationId, ...result });
	return result;
}

/**
 * Store the candidates that are actually new.
 *
 * A near-word-for-word repeat bumps the existing row instead of adding
 * another: the same preference stated in three conversations is one fact
 * observed three times, and recording it three times would let it dominate
 * every recall. A candidate that only reads like stored memories goes to the
 * model to judge (`dedupe.ts`), since paraphrases and added details score
 * below the repeat threshold.
 */
async function storeCandidates(
	candidates: ReturnType<typeof parseSubmittedMemories>,
	conversationId: string
): Promise<ExtractionResult> {
	const counts = { added: 0, deduped: 0, merged: 0 };
	const toReview: ReviewItem[] = [];
	for (const candidate of candidates) {
		try {
			const existing = await invoke<MemoryHit | null>('memory_find_similar', {
				content: candidate.content,
				threshold: DEDUPE_THRESHOLD
			});
			if (existing) {
				await invoke('memory_touch', { id: existing.id });
				counts.deduped++;
				continue;
			}
			const neighbors = await closeMemories(candidate.content);
			if (neighbors.length > 0) toReview.push({ candidate, neighbors });
			else await addCandidate(candidate, conversationId, counts);
		} catch (e) {
			// One bad candidate must not abandon the rest of the batch.
			logDebug('memory', 'storing a candidate failed', {
				content: candidateForLog(candidate),
				error: errMessage(e)
			});
		}
	}
	if (toReview.length > 0) await applyReview(toReview, conversationId, counts);
	return counts;
}

/**
 * A candidate for an error entry: the start of the fact when verbose payloads
 * are on, its length otherwise, since it is something the user said.
 */
function candidateForLog(candidate: SubmittedMemory): string {
	return privateTextForLog(candidate.content);
}

async function addCandidate(
	candidate: SubmittedMemory,
	conversationId: string,
	counts: { added: number }
): Promise<void> {
	await invoke('memory_add', {
		content: candidate.content,
		category: candidate.category,
		sourceConversationId: conversationId,
		// This pass inferred it; remember_this is the other origin.
		origin: 'extracted'
	});
	counts.added++;
}

/**
 * Judge the candidates that read like stored memories, and act on it. If the
 * review fails they are stored as new, as they were before it existed.
 */
async function applyReview(
	items: ReviewItem[],
	conversationId: string,
	counts: { added: number; deduped: number; merged: number }
): Promise<void> {
	let decisions: Decision[];
	try {
		decisions = await reviewCandidates(items);
	} catch (e) {
		logDebug('memory', 'duplicate review failed; storing as new', { error: errMessage(e) });
		decisions = items.map(() => ({ action: 'new' }));
	}
	for (const [i, item] of items.entries()) {
		const d = decisions[i];
		try {
			if (d.action === 'same') {
				await invoke('memory_touch', { id: d.id });
				counts.deduped++;
			} else if (d.action === 'update') {
				await invoke('memory_update', { id: d.id, content: d.content });
				await invoke('memory_touch', { id: d.id });
				counts.merged++;
			} else {
				await addCandidate(item.candidate, conversationId, counts);
			}
		} catch (e) {
			logDebug('memory', 'acting on a duplicate decision failed', {
				content: candidateForLog(item.candidate),
				error: errMessage(e)
			});
		}
	}
}
