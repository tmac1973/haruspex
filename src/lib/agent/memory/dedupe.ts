/**
 * Settings → Memory's tidy-up: stored memories that say what another already
 * says.
 *
 * Similarity alone can't find them. Paraphrases of one fact score 0.87–0.89,
 * and a fact that adds a detail ("is building Haruspex, and adding 3D model
 * generation") scores about 0.77 against the plain one, the same as two
 * unrelated facts about the same person. So pairs within REVIEW_SIMILARITY go
 * to the model, which groups the real duplicates, each group with a merged
 * sentence the user approves, edits or skips.
 *
 * The extraction pass runs the same kind of review on each new fact in
 * `haruspex-core` (`memory_pipeline::extraction`).
 */

import { callRpc } from '#lib/ipc/transport.ts';
import type { MemoryMeta } from '#lib/ipc/gen/MemoryMeta.ts';
import type { MemoryPair } from '#lib/ipc/gen/MemoryPair.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { getToolSchemas } from '#lib/agent/tools/index.ts';
import { GROUP_MEMORIES_TOOL } from '#lib/agent/tools/memory.ts';

/** Stored memories at least this alike are shown to the model to judge. */
export const REVIEW_SIMILARITY = 0.7;
/** At most this many candidate pairs in one tidy-up. */
const MAX_PAIRS = 40;

const asString = (v: unknown) => (typeof v === 'string' ? v.trim() : '');

/** A sentence fit to store: two words is not a memory, and a paragraph is a summary. */
const storable = (s: string) => s.length >= 8 && s.length <= 400;

/** Stored memories the tidy-up suggests merging into one. */
export interface DuplicateGroup {
	memories: MemoryMeta[];
	/** The model's sentence for the merged memory; the user may edit it. */
	content: string;
	/** The memory that stays: one the user saved, else the oldest. */
	keepId: string;
}

/** The memory to keep from a group: one the user saved, else the oldest. */
export function keeper(memories: MemoryMeta[]): MemoryMeta {
	return [...memories].sort(
		(a, b) =>
			Number(b.origin === 'explicit') - Number(a.origin === 'explicit') ||
			a.created_at - b.created_at
	)[0];
}

/**
 * The model's groups, checked: ids it was shown, at least two per group, no
 * memory in two groups, and a storable sentence.
 */
export function parseGroups(args: unknown, shown: Map<string, MemoryMeta>): DuplicateGroup[] {
	const raw = (args as { groups?: unknown } | undefined)?.groups;
	if (!Array.isArray(raw)) return [];
	const used = new Set<string>();
	const out: DuplicateGroup[] = [];
	for (const g of raw) {
		if (!g || typeof g !== 'object') continue;
		const r = g as Record<string, unknown>;
		const ids = Array.isArray(r.ids)
			? [...new Set(r.ids.map(asString))].filter((id) => shown.has(id) && !used.has(id))
			: [];
		const content = asString(r.content);
		if (ids.length < 2 || !storable(content)) continue;
		ids.forEach((id) => used.add(id));
		const memories = ids.map((id) => shown.get(id)!);
		out.push({ memories, content, keepId: keeper(memories).id });
	}
	return out;
}

function groupSystemPrompt(): string {
	return [
		"You tidy a personal assistant's long-term memory. Below are stored memories about",
		'the user, and pairs of them that read alike. Find the ones that are duplicates: they',
		'say the same thing, or one adds a detail to the other about the same project, tool,',
		'device or preference. Memories that are only related are not duplicates.',
		'For each group of duplicates, write ONE sentence, third person about the user, that',
		'keeps everything true from the group. Where they disagree, keep what is most likely',
		'right, and favour memories marked (saved by the user).',
		`Report by calling \`${GROUP_MEMORIES_TOOL}\` once. An empty list is fine.`
	].join('\n');
}

function groupMessage(memories: MemoryMeta[], pairs: MemoryPair[]): string {
	const list = memories
		.map(
			(m) =>
				`- [${m.id}] ${m.content} (${m.origin === 'explicit' ? 'saved by the user' : 'learned'})`
		)
		.join('\n');
	const alike = pairs.map((p) => `- ${p.a.id} and ${p.b.id}`).join('\n');
	return `MEMORIES:\n${list}\n\nPAIRS THAT READ ALIKE:\n${alike}`;
}

/**
 * The tidy-up's suggestions: stored memories that read alike, grouped by the
 * model into real duplicates, each with a merged sentence. Empty when nothing
 * reads alike.
 */
export async function findDuplicateGroups(): Promise<DuplicateGroup[]> {
	const pairs = await callRpc<MemoryPair[]>('memory_similar_pairs', {
		minSimilarity: REVIEW_SIMILARITY,
		limit: MAX_PAIRS
	});
	if (pairs.length === 0) return [];
	const shown = new Map<string, MemoryMeta>();
	for (const p of pairs) {
		shown.set(p.a.id, p.a);
		shown.set(p.b.id, p.b);
	}
	const tools = getToolSchemas({
		hasWorkingDir: false,
		toolAllowlist: [GROUP_MEMORIES_TOOL]
	}) as unknown as Record<string, unknown>[];
	const res = await rpc.core_ephemeral_turn({
		req: {
			systemPrompt: groupSystemPrompt(),
			userMessage: groupMessage([...shown.values()], pairs),
			thinkingEnabled: false,
			maxIterations: 2,
			forceFinalTool: GROUP_MEMORIES_TOOL,
			overrideTools: tools
		}
	});
	const args: unknown = res.forcedToolArgs;

	return parseGroups(args, shown);
}

/** Merge a group the user approved: the keeper takes `content`, the rest go. */
export function mergeGroup(group: DuplicateGroup, content: string): Promise<void> {
	return callRpc('memory_merge', {
		keepId: group.keepId,
		deleteIds: group.memories.map((m) => m.id).filter((id) => id !== group.keepId),
		content
	});
}
