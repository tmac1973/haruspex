/**
 * The turn-start line for a session whose pull request ended between its
 * turns (#1453). Merging or closing a PR sends a desktop notification and
 * turns Auto-fix off, but wakes no turn: without this the agent still took
 * the PR for open, and its next commit would have gone to a finished branch.
 */
import type { CodeSessionPr } from '#lib/ipc/gen/CodeSessionPr.ts';

export interface PrEndedNotice {
	/** What to tell the agent, or null when there is nothing new. */
	text: string | null;
	/** What it has now been told, for the next call's `told`. */
	told: string | null;
}

/**
 * The line for `row` when its PR is merged or closed and the agent hasn't
 * been told so yet (`told` is the last call's `told`). Once per PR per state.
 */
export function prEndedNotice(row: CodeSessionPr | null, told: string | null): PrEndedNotice {
	const snap = row?.snapshot;
	if (!row || !snap || snap.state === 'open') return { text: null, told };
	const key = `${row.repo}#${row.number}:${snap.state}`;
	if (key === told) return { text: null, told };
	const head = snap.head_branch || row.head_branch;
	const base = snap.base_branch || 'the default branch';
	const text =
		snap.state === 'merged'
			? `This session's pull request #${row.number} was merged into '${base}'. Its branch '${head}' is finished: for a new change, start a new branch from an up-to-date '${base}' rather than committing to '${head}'.`
			: `This session's pull request #${row.number} was closed without being merged. Don't push more work to '${head}' unless the user asks for it.`;
	return { text, told: key };
}
