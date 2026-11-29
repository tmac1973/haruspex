/**
 * GitHub requests' Work stage, one request at a time: claim it, then
 * investigate it in a fresh worktree or fix it (`fix.ts`), and post the
 * result. See `pipeline.ts`.
 */
import { errMessage, normalizeAbort } from '#lib/utils/error.ts';
import { findPost, issueThread, postComment, type ThreadComment } from '#lib/github/requests.ts';
import type { GitHubRequestRow } from '#lib/stores/githubRequests.ts';
import { runFixStages } from '#lib/agent/jobs/types/github-requests/fix.ts';
import { claimMarker, parseClaim } from '#lib/agent/jobs/types/github-requests/trigger.ts';
import {
	fitFindings,
	INVESTIGATE_TOOLS,
	investigateMessage,
	SYSTEM_PROMPT
} from '#lib/agent/jobs/types/github-requests/prompt.ts';
import {
	dropWorktree,
	label,
	makeWorktree,
	nonce,
	patch,
	setState,
	shortError,
	throwIfAborted,
	WORK,
	type Run
} from '#lib/agent/jobs/types/github-requests/run.ts';

/** The winning claim for `commentId`: the owner's oldest, ties to the lower id. */
function winningClaim(owner: string, comments: ThreadComment[], commentId: number) {
	const claims = comments
		.filter((c) => c.author.toLowerCase() === owner.toLowerCase())
		.map((c) => ({ c, claim: parseClaim(c.body) }))
		.filter((x) => x.claim?.commentId === commentId)
		.sort((a, b) => a.c.createdAt - b.c.createdAt || a.c.id - b.c.id);
	return claims[0] ?? null;
}

/**
 * Claim a queued or claiming row. Returns the row in `investigating` (or
 * `planning_fix`) when this computer has it, or null when it stopped: claimed elsewhere, or waiting for
 * the next Check.
 */
async function claim(run: Run, row: GitHubRequestRow): Promise<GitHubRequestRow | null> {
	row = await setState(row, 'claiming', { runId: run.ctx.runId });
	let thread = await issueThread(row.repo, row.issueNumber);
	const ours = (n: string | null) =>
		n !== null && thread.comments.some((c) => parseClaim(c.body)?.nonce === n);
	// A claim post that never landed: claim again, with a new nonce.
	if (row.claimNonce && !ours(row.claimNonce) && row.claimCommentId === null) {
		row = await patch(row, { claimNonce: '' });
	}
	if (!row.claimNonce) {
		const n = nonce();
		row = await patch(row, { claimNonce: n });
		const doing = row.verb === 'fix' ? 'Working on a fix.' : 'Investigating.';
		const body = `${claimMarker(row.commentId, n)}\nPicked up on \`${run.host}\`. ${doing}`;
		try {
			const posted = await postComment(row.repo, row.issueNumber, body, n);
			row = await patch(row, { claimCommentId: posted.id });
		} catch (e) {
			await patch(row, { reason: 'post_failed' });
			run.workLog.push(`- ${label(row)}: couldn't post the claim (${errMessage(e)}).`);
			return null;
		}
		thread = await issueThread(row.repo, row.issueNumber);
	}
	const winner = winningClaim(run.owner, thread.comments, row.commentId);
	if (!winner || !ours(row.claimNonce)) {
		// GitHub hasn't shown our claim yet; the next Check looks again.
		run.workLog.push(`- ${label(row)}: waiting for the claim to show on GitHub.`);
		return null;
	}
	if (winner.claim!.nonce !== row.claimNonce) {
		await setState(row, 'ignored', { reason: 'claimed_elsewhere' });
		run.counts.ignored++;
		run.workLog.push(`- ${label(row)}: another computer picked it up.`);
		return null;
	}
	const next = row.verb === 'fix' ? 'planning_fix' : 'investigating';
	return setState(row, next, { claimedAt: Date.now(), reason: '' });
}

/** Run the investigate turn. The row in `posting` with its findings, or null to retry. */
async function investigate(run: Run, row: GitHubRequestRow): Promise<GitHubRequestRow | null> {
	const { ctx } = run;
	const made = await makeWorktree(run, row);
	if (!made) return null;
	row = made.row;
	try {
		const thread = await issueThread(row.repo, row.issueNumber);
		const result = await ctx.runJobTurn({
			systemPrompt: SYSTEM_PROMPT,
			userMessage: investigateMessage(row.repo, row.notes, thread, row.commentId),
			contextSize: ctx.contextSize(),
			toolAllowlist: INVESTIGATE_TOOLS,
			interactive: false,
			keepCutOffAnswer: true,
			workingDir: row.worktree!,
			turnKind: 'github_requests.investigate',
			...ctx.buildStreamCallbacks(WORK)
		});
		const findings = fitFindings(result.finalText);
		if (!findings) throw new Error('the investigation produced no answer');
		return await setState(row, 'posting', { resultText: findings, reason: '' });
	} catch (e) {
		const { aborted, msg } = normalizeAbort(e);
		// A stopped run leaves the row investigating, for the next run.
		if (aborted) throw e;
		// Kept for the failure note, should the last retry fail too.
		await patch(row, { reason: 'run_failed', resultText: shortError(msg) });
		run.workLog.push(`- ${label(row)}: the investigation failed (${msg}); it will be retried.`);
		return null;
	} finally {
		await dropWorktree(row);
	}
}

function footer(run: Run, fix: boolean): string {
	const model = run.ctx.describeModel(run.ctx.job).label;
	const how = fix
		? `Fixed by ${model} on \`${run.host}\`, with the network off.`
		: `Investigated by ${model} on \`${run.host}\`, reading the code only.`;
	return `\n\n---\n<sub>${how}</sub>`;
}

/** Post a posting row's findings, or a fix's pull request link, once. */
async function post(run: Run, row: GitHubRequestRow): Promise<void> {
	const fix = row.prUrl !== null;
	let url: string | null = null;
	if (row.postNonce) {
		// A resumed row: its post may have landed before the run was cut off.
		url = (await findPost(row.repo, row.issueNumber, row.postNonce))?.url ?? null;
	} else {
		row = await patch(row, { postNonce: nonce() });
	}
	if (url === null) {
		try {
			const body = `${row.resultText ?? ''}${footer(run, fix)}`;
			url = (await postComment(row.repo, row.issueNumber, body, row.postNonce!)).url;
		} catch (e) {
			await patch(row, { reason: 'post_failed' });
			run.workLog.push(`- ${label(row)}: couldn't post the result (${errMessage(e)}).`);
			return;
		}
	}
	row = await setState(row, fix ? 'pr_opened' : 'posted', { resultCommentUrl: url, reason: '' });
	if (fix) await dropWorktree(row);
	run.counts.posted++;
	run.items.push({ id: String(row.id), title: label(row), url: fix ? row.prUrl! : url });
	run.workLog.push(`- ${label(row)}: ${fix ? `posted ${row.prUrl}` : 'posted the findings'}.`);
}

/**
 * Take one row as far as it goes this run. A GitHub error leaves it in its
 * state for the next Check, and the run goes on to the next row.
 */
export async function work(run: Run, row: GitHubRequestRow): Promise<void> {
	throwIfAborted(run);
	try {
		let next: GitHubRequestRow | null = row;
		if (next.state === 'queued' || next.state === 'claiming') next = await claim(run, next);
		if (next?.state === 'investigating') next = await investigate(run, next);
		if (next) next = await runFixStages(run, next);
		if (next?.state === 'posting') await post(run, next);
	} catch (e) {
		if (normalizeAbort(e).aborted) throw e;
		run.workLog.push(`- ${label(row)}: ${errMessage(e)}. The next check tries again.`);
	}
}
