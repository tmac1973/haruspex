/**
 * What this window's turns are waiting on a person for, as engine prompts,
 * and answering them from elsewhere.
 *
 * Each prompt store keeps its own pending request; a prompt's id is given
 * the first time its request object is seen, so it stays the same while it
 * shows and the next request gets a new one. An answer must name the prompt
 * showing now: two screens answering the same prompt can't have the slower
 * one answer whatever came next.
 */
import { untrack } from 'svelte';
import {
	getPendingCommandApproval,
	getQueuedCommandApprovals,
	resolveCommandApproval
} from '#lib/stores/codeCommandApproval.svelte.ts';
import { getPendingConflict, resolveConflict } from '#lib/stores/fileConflict.svelte.ts';
import { getPendingMcpApproval, resolveMcpApproval } from '#lib/stores/mcpApproval.svelte.ts';
import {
	getPendingMemoryApproval,
	resolveMemoryApproval
} from '#lib/stores/memoryApproval.svelte.ts';
import { getPendingApproval, resolveApproval } from '#lib/stores/sandboxApproval.svelte.ts';
import { getPendingRepoTrust, resolveRepoTrust } from '#lib/stores/repoTrust.svelte.ts';
import {
	getPendingScreenCapture,
	resolveScreenCapture
} from '#lib/stores/screenCaptureApproval.svelte.ts';
import { getPendingCameraUse, resolveCameraUse } from '#lib/stores/cameraApproval.svelte.ts';
import { getPendingSkillApproval, resolveSkillApproval } from '#lib/stores/skillApproval.svelte.ts';
import { getPendingQuestion, resolveUserQuestion } from '#lib/stores/userQuestion.svelte.ts';
import type { Prompt, PromptAnswer, PromptEvent } from '#lib/engine/types.ts';
import { requestsNotShown } from '#lib/stores/approvalQueue.svelte.ts';
import { snapshot } from '#lib/utils/snapshot.ts';

const ids = new WeakMap<object, string>();
let next = 0;

function idFor(label: string, request: object): string {
	let id = ids.get(request);
	if (!id) {
		id = `${label}:${++next}`;
		ids.set(request, id);
	}
	return id;
}

/**
 * Not another computer's prompt, shown here to answer (plan/archive/instance-sync/):
 * that one is its own computer's to publish. Publishing it again would hand
 * it on to this computer's clients, and back to its own computer as this
 * one's, for ever. Nor a browser's, which core has sent to the browsers.
 */
function mine(request: { origin?: unknown }): boolean {
	return !request.origin;
}

/** Every prompt showing in this window, oldest kind first. */
export function currentPrompts(label: string): Prompt[] {
	const out: Prompt[] = [];
	const command = getPendingCommandApproval();
	if (command && mine(command)) {
		out.push({
			promptId: idFor(label, command),
			kind: 'command',
			sessionId: command.sessionId,
			answerable: true,
			requester: command.requester,
			detail: {
				command: command.command,
				reasons: command.reasons.map((r) => r.label),
				queued: getQueuedCommandApprovals(),
				sessionAllowed: command.sessionAllowed
			}
		});
	}
	const question = getPendingQuestion();
	if (question && mine(question)) {
		out.push({
			promptId: idFor(label, question),
			kind: 'question',
			sessionId: question.sessionId ?? null,
			chatId: question.chatId ?? null,
			runId: question.runId ?? null,
			answerable: true,
			requester: null,
			detail: {
				question: question.question,
				body: question.body ?? null,
				options: question.options,
				allowMultiple: question.allowMultiple ?? false,
				...(question.askedBy ? { askedBy: question.askedBy } : {}),
				...(question.decline ? { decline: question.decline } : {})
			}
		});
	}
	// The sandbox and memory ask on behalf of the chat whose turn runs.
	const sandbox = getPendingApproval();
	if (sandbox && mine(sandbox)) {
		out.push({
			promptId: idFor(label, sandbox),
			kind: 'sandbox',
			sessionId: null,
			chatId: sandbox.chatId,
			answerable: true,
			requester: null,
			detail: { code: sandbox.code, mode: sandbox.mode }
		});
	}
	const memory = getPendingMemoryApproval();
	if (memory && mine(memory)) {
		out.push({
			promptId: idFor(label, memory),
			kind: 'memory',
			sessionId: null,
			chatId: memory.chatId,
			answerable: true,
			requester: null,
			detail: { content: memory.content, category: memory.category }
		});
	}
	const mcp = getPendingMcpApproval();
	if (mcp && mine(mcp)) {
		out.push({
			promptId: idFor(label, mcp),
			kind: 'mcp',
			sessionId: mcp.sessionId ?? null,
			answerable: true,
			requester: null,
			detail: {
				server: mcp.serverLabel,
				tool: mcp.toolName,
				description: mcp.description,
				annotations: mcp.annotations,
				args: mcp.args,
				alwaysAsk: mcp.alwaysAsk === true,
				why: mcp.why ?? null
			}
		});
	}
	const skill = getPendingSkillApproval();
	if (skill && mine(skill)) {
		out.push({
			promptId: idFor(label, skill),
			kind: 'skill',
			sessionId: skill.sessionId ?? null,
			answerable: true,
			requester: null,
			detail: {
				kind: skill.kind,
				name: skill.name,
				update: skill.update,
				dir: skill.dir,
				project: skill.project,
				text: skill.text,
				current: skill.current
			}
		});
	}
	const trust = getPendingRepoTrust();
	if (trust && mine(trust)) {
		out.push({
			promptId: idFor(label, trust),
			kind: 'repo-trust',
			sessionId: null,
			answerable: true,
			requester: null,
			detail: {
				root: trust.root,
				skills: trust.skills,
				agentsMd: trust.agentsMd,
				change: trust.change ?? null
			}
		});
	}
	const screen = getPendingScreenCapture();
	if (screen && mine(screen)) {
		out.push({
			promptId: idFor(label, screen),
			kind: 'screen-capture',
			sessionId: screen.sessionId,
			chatId: screen.chatId,
			answerable: true,
			requester: null,
			detail: { target: screen.target }
		});
	}
	const camera = getPendingCameraUse();
	if (camera && mine(camera)) {
		out.push({
			promptId: idFor(label, camera),
			kind: 'camera',
			sessionId: camera.sessionId ?? null,
			chatId: camera.chatId ?? null,
			answerable: true,
			requester: null,
			detail: { cameras: camera.cameras, action: camera.action }
		});
	}
	const conflict = getPendingConflict();
	if (conflict && mine(conflict)) {
		out.push({
			promptId: idFor(label, conflict),
			kind: 'file-conflict',
			sessionId: null,
			chatId: conflict.chatId,
			answerable: true,
			requester: null,
			detail: { path: conflict.path, choices: ['overwrite', 'counter', 'cancel'] }
		});
	}
	return snapshot(out);
}

/**
 * Whether something has to be answered on screen before the turn of `session`
 * can go on: a prompt of its own waits behind another's, or one shows that
 * doesn't say who asks.
 */
export function needsScreen(label: string, session: string): boolean {
	const own = requestsNotShown().some((request) => {
		const { sessionId, chatId } = request as { sessionId?: unknown; chatId?: unknown };
		return (sessionId ?? chatId) === session;
	});
	return own || currentPrompts(label).some((p) => !(p.sessionId ?? p.chatId ?? p.runId));
}

/**
 * Answer the prompt `promptId`, which must be the one showing. Saving a skill
 * writes the file first, as the desktop's modal does: if that fails, the
 * error comes back and the prompt stays.
 */
export async function answerPrompt(
	label: string,
	promptId: string,
	answer: PromptAnswer
): Promise<void> {
	const prompt = currentPrompts(label).find((p) => p.promptId === promptId);
	if (!prompt) throw new Error(`prompt ${promptId} is not showing (answered, or withdrawn)`);
	if (!prompt.answerable) throw new Error(`a ${prompt.kind} prompt is answered at the desktop`);
	if (prompt.kind !== answer.kind) {
		throw new Error(`prompt ${promptId} is a ${prompt.kind} prompt, not ${answer.kind}`);
	}
	switch (answer.kind) {
		case 'command':
			return resolveCommandApproval(answer.choice);
		case 'question':
			return resolveUserQuestion(answer.answer);
		case 'sandbox':
			return resolveApproval(answer.choice);
		case 'memory':
			return resolveMemoryApproval(answer.choice);
		case 'mcp':
			return resolveMcpApproval(answer.choice);
		case 'repo-trust':
			return resolveRepoTrust(answer.trust);
		case 'screen-capture':
			return resolveScreenCapture(answer.choice);
		case 'camera':
			return resolveCameraUse(answer.choice);
		case 'file-conflict':
			// Anything but these three would fall through to "keep both" and write.
			if (!['overwrite', 'counter', 'cancel'].includes(answer.choice)) {
				throw new Error(`a file-conflict choice is overwrite, counter or cancel`);
			}
			return resolveConflict(answer.choice);
		case 'skill':
			return answerSkill(answer);
	}
}

async function answerSkill(answer: Extract<PromptAnswer, { kind: 'skill' }>): Promise<void> {
	const skill = getPendingSkillApproval();
	if (!skill) return;
	if (answer.action === 'reject') {
		return resolveSkillApproval({ kind: 'rejected', reason: answer.reason });
	}
	const text = answer.text ?? skill.text;
	await skill.save(text);
	// Still the one showing: another screen may have answered meanwhile.
	if (getPendingSkillApproval() === skill) {
		resolveSkillApproval({ kind: 'saved', edited: text !== skill.text });
	}
}

/** Send `prompt` and `prompt-cleared` events as this window's prompts change. */
export function watchPrompts(label: string, sink: (e: PromptEvent) => void): () => void {
	let seq = 0;
	// Bookkeeping for the diff below, never rendered: plain Maps, not SvelteMap.
	// eslint-disable-next-line svelte/prefer-svelte-reactivity
	let shown = new Map<string, Prompt>();
	return $effect.root(() => {
		$effect(() => {
			const now = currentPrompts(label);
			untrack(() => {
				// eslint-disable-next-line svelte/prefer-svelte-reactivity
				const nowIds = new Map(now.map((p) => [p.promptId, p]));
				for (const [id, p] of shown) {
					if (!nowIds.has(id)) {
						sink({ seq: ++seq, sessionId: p.sessionId, type: 'prompt-cleared', promptId: id });
					}
				}
				for (const p of now) {
					const before = shown.get(p.promptId);
					if (!before || JSON.stringify(before) !== JSON.stringify(p)) {
						sink({ seq: ++seq, sessionId: p.sessionId, type: 'prompt', prompt: p });
					}
				}
				shown = nowIds;
			});
		});
	});
}
