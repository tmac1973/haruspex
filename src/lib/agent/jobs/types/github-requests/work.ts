/**
 * GitHub requests' Work stage, one request at a time: claim it, investigate
 * it in a fresh worktree, and post the findings. See `pipeline.ts`.
 */
import { invoke } from '@tauri-apps/api/core';
import { errMessage, normalizeAbort } from '#lib/utils/error.ts';
import { findPost, issueThread, postComment, type ThreadComment } from '#lib/github/requests.ts';
import { createJobWorktree, jobWorktreeKey } from '#lib/code/jobWorktree.ts';
import type { GitHubRequestRow } from '#lib/stores/githubRequests.ts';
import { checkoutFor } from '#lib/agent/jobs/types/github-requests/config.ts';
import { claimMarker, parseClaim } from '#lib/agent/jobs/types/github-requests/trigger.ts';
import {
	fitFindings,
	INVESTIGATE_TOOLS,
	investigateMessage,
	SYSTEM_PROMPT
} from '#lib/agent/jobs/types/github-requests/prompt.ts';
import {
	dropWorktree,
	fail,
	label,
	nonce,
	patch,
	postFailure,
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
 * Claim a queued or claiming row. Returns the row in `investigating` when this
 * computer has it, or null when it stopped: claimed elsewhere, or waiting for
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
		const body = `${claimMarker(row.commentId, n)}\nPicked up on \`${run.host}\`. Investigating.`;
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
	return setState(row, 'investigating', { claimedAt: Date.now(), reason: '' });
}

/** Make the row's worktree. Null (and the row failed) when it couldn't. */
async function worktreeFor(run: Run, row: GitHubRequestRow): Promise<GitHubRequestRow | null> {
	row = await dropWorktree(row);
	const checkout = checkoutFor(run.config, row.repo);
	let error: string | null = null;
	if (!checkout) error = `${row.repo} is no longer listed in the job`;
	else {
		try {
			const found = await invoke<string | null>('code_checkout_find', {
				repo: row.repo,
				roots: [checkout]
			});
			if (!found) error = `${checkout} is not a checkout of ${row.repo}`;
		} catch (e) {
			error = errMessage(e);
		}
	}
	if (error === null) {
		try {
			const name = row.repo.split('/')[1] ?? row.repo;
			const wt = await createJobWorktree(checkout!, jobWorktreeKey(name, row.issueNumber, row.id));
			if (wt.warning) run.workLog.push(`- ${label(row)}: ${wt.warning}`);
			return patch(row, { worktree: wt.path });
		} catch (e) {
			error = errMessage(e);
		}
	}
	await postFailure(run, row, `couldn't make a worktree: ${error}`);
	await fail(run, row, 'worktree_failed', error);
	return null;
}

/** Run the investigate turn. The row in `posting` with its findings, or null to retry. */
async function investigate(run: Run, row: GitHubRequestRow): Promise<GitHubRequestRow | null> {
	const { ctx } = run;
	const made = await worktreeFor(run, row);
	if (!made) return null;
	row = made;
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

function footer(run: Run): string {
	const model = run.ctx.describeModel(run.ctx.job).label;
	return `\n\n---\n<sub>Investigated by ${model} on \`${run.host}\`, reading the code only.</sub>`;
}

/** Post a posting row's findings, once. */
async function post(run: Run, row: GitHubRequestRow): Promise<void> {
	let url: string | null = null;
	if (row.postNonce) {
		// A resumed row: its post may have landed before the run was cut off.
		url = (await findPost(row.repo, row.issueNumber, row.postNonce))?.url ?? null;
	} else {
		row = await patch(row, { postNonce: nonce() });
	}
	if (url === null) {
		try {
			const body = `${row.resultText ?? ''}${footer(run)}`;
			url = (await postComment(row.repo, row.issueNumber, body, row.postNonce!)).url;
		} catch (e) {
			await patch(row, { reason: 'post_failed' });
			run.workLog.push(`- ${label(row)}: couldn't post the findings (${errMessage(e)}).`);
			return;
		}
	}
	await setState(row, 'posted', { resultCommentUrl: url, reason: '' });
	run.counts.posted++;
	run.items.push({ id: String(row.id), title: label(row), url });
	run.workLog.push(`- ${label(row)}: posted the findings.`);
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
		if (next?.state === 'posting') await post(run, next);
	} catch (e) {
		if (normalizeAbort(e).aborted) throw e;
		run.workLog.push(`- ${label(row)}: ${errMessage(e)}. The next check tries again.`);
	}
}
