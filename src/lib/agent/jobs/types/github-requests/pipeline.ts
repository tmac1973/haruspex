/**
 * GitHub requests: act on `/haruspex investigate` and `/haruspex fix`
 * comments the token owner leaves on issues in the listed repos.
 *
 * Two stages.
 * - Check (no model): pick up what an earlier run left open, then read each
 *   repo's issues changed since its last clean poll and sort every new
 *   trigger with `decide`. Each trigger gets a row, ignored ones included,
 *   so none is looked at twice.
 * - Work: one request at a time. Claim it with a marked "picked up" comment
 *   (when two computers run the job, the older claim wins), then investigate
 *   it in a fresh worktree with read-only tools and post the findings, or
 *   fix it (`fix.ts`): a confined coding job, checks with the network off,
 *   a guarded push and a draft pull request.
 *
 * Every state change is written to `github_requests` before the action it
 * guards, and every post carries a nonce stored first, so a run cut off
 * anywhere resumes without a second claim or a second post.
 */
import { invoke } from '@tauri-apps/api/core';
import { markRunStarted } from '#lib/stores/jobRuns.svelte.ts';
import { errMessage, normalizeAbort } from '#lib/utils/error.ts';
import type { JobRunContext, PlannedStep } from '#lib/agent/jobs/types/types.ts';
import type { ResultSchema } from '#lib/agent/jobs/cardResult.ts';
import { stepMarkers } from '#lib/agent/jobs/stepMarkers.ts';
import { localMidnight } from '#lib/agent/jobs/triageTime.ts';
import { serverNotice } from '#lib/home/github.ts';
import {
	changedIssues,
	issueThread,
	ownerLogin,
	type ChangedIssue,
	type ThreadComment
} from '#lib/github/requests.ts';
import { removeJobWorktree } from '#lib/code/jobWorktree.ts';
import { settleFixing, sweepKeptWorktrees } from '#lib/agent/jobs/types/github-requests/fix.ts';
import { removeFixJob } from '#lib/agent/jobs/types/github-requests/fixJob.ts';
import {
	countGitHubRequestsSince,
	getGitHubRequest,
	getGitHubRequestCursor,
	gitHubIssueBusy,
	gitHubRequestByComment,
	insertGitHubRequest,
	openGitHubRequests,
	pruneGitHubRequests,
	setGitHubRequestCursor,
	type GitHubRequestReason,
	type GitHubRequestRow
} from '#lib/stores/githubRequests.ts';
import {
	listedRepos,
	parseGitHubRequestsConfig
} from '#lib/agent/jobs/types/github-requests/config.ts';
import { SUPPORTED_VERBS } from '#lib/agent/jobs/types/github-requests/verbs.ts';
import { decide, type TriageDecision } from '#lib/agent/jobs/types/github-requests/triage.ts';
import { parseTrigger, type Trigger } from '#lib/agent/jobs/types/github-requests/trigger.ts';
import {
	CHECK,
	dropWorktree,
	fail,
	fixAvailable,
	patch,
	postFailure,
	throwIfAborted,
	WORK,
	type Run
} from '#lib/agent/jobs/types/github-requests/run.ts';
import { work } from '#lib/agent/jobs/types/github-requests/work.ts';

export type { PostedItem } from '#lib/agent/jobs/types/github-requests/run.ts';

/** Retries of a cut-off or failed step; the next Check after the last gives up. */
export const MAX_ATTEMPTS = 2;
/** A poll looks this far behind its cursor, for issues GitHub updated late. */
export const POLL_OVERLAP_MS = 10 * 60 * 1000;

export function planGitHubRequestsSteps(): PlannedStep[] {
	return [
		{ authored: 'Check', deepResearch: false, description: 'Checks issues for requests.' },
		{ authored: 'Work', deepResearch: false, description: 'Investigates each one and replies.' }
	];
}

export const resultSchema: ResultSchema = {
	idField: 'id',
	fields: { title: 'string', url: 'string' },
	max: 50
};

// ── Check ───────────────────────────────────────────────────────────────

/** What a row's state gives up with when its last failed try left no reason. */
const STATE_REASON: Partial<Record<string, GitHubRequestReason>> = {
	claiming: 'post_failed',
	investigating: 'run_failed',
	planning_fix: 'run_failed',
	fixing: 'run_failed',
	verifying: 'verify_failed',
	pushing: 'push_failed',
	posting: 'post_failed'
};

/** What the issue is told when a claimed row in this state runs out of tries. */
const GIVE_UP_NOTE: Partial<Record<string, string>> = {
	investigating: 'the investigation was cut off',
	planning_fix: 'the fix plan was cut off',
	fixing: "the coding run couldn't be started",
	verifying: 'the checks were cut off',
	pushing: 'the push was cut off'
};

/**
 * Rows an earlier run left open, counted as a try each. Returns those to
 * work again; ones out of tries fail, with a note on the issue when it was
 * the work that kept failing. A fix whose coding run is still going is left
 * alone and costs no try. A failed fix keeps its worktree.
 */
async function resume(run: Run): Promise<GitHubRequestRow[]> {
	const again: GitHubRequestRow[] = [];
	for (let row of await openGitHubRequests(run.ctx.job.id)) {
		throwIfAborted(run);
		if (row.state === 'queued') {
			again.push(row);
			continue;
		}
		if (row.state === 'fixing') {
			const settled = await settleFixing(run, row);
			if (settled === 'wait' || settled === 'done') continue;
			if (settled !== 'restart') {
				again.push(settled);
				continue;
			}
		}
		const reason = STATE_REASON[row.state];
		if (!reason) continue;
		row = await patch(row, { attempts: row.attempts + 1 });
		if (row.attempts <= MAX_ATTEMPTS) {
			again.push(row);
			continue;
		}
		if (row.verb !== 'fix') row = await dropWorktree(row);
		const why = (row.reason as GitHubRequestReason | null) ?? reason;
		const note = GIVE_UP_NOTE[row.state];
		if (note && row.claimedAt !== null) await postFailure(run, row, row.resultText ?? note);
		await fail(run, row, why, `gave up after ${MAX_ATTEMPTS + 1} tries`);
	}
	return again;
}

/** Whether to act on one new trigger, from the facts in the store. */
async function decideComment(
	run: Run,
	repo: string,
	issue: ChangedIssue,
	c: ThreadComment,
	trigger: Trigger,
	now: number
): Promise<TriageDecision> {
	const { job } = run.ctx;
	return decide({
		comment: { author: c.author, createdAt: c.createdAt, updatedAt: c.updatedAt },
		inStore: false,
		ownerLogin: run.owner,
		jobCreatedAt: job.created_at,
		repo,
		listedRepos: listedRepos(run.config).map((r) => r.repo),
		isPullRequest: issue.isPullRequest,
		verb: trigger.verb,
		supportedVerbs: SUPPORTED_VERBS,
		fixAvailable: trigger.verb === 'fix' && (await fixAvailable(run)),
		issueBusy: await gitHubIssueBusy(job.id, repo, issue.number),
		// Read fresh, so triggers queued earlier in this poll count.
		claimedToday: await countGitHubRequestsSince(job.id, localMidnight(now)),
		dailyLimit: run.config.dailyLimit
	});
}

/** Record one comment's trigger, if it has a new one. Its row when it was queued. */
async function sortComment(
	run: Run,
	repo: string,
	issue: ChangedIssue,
	c: ThreadComment,
	now: number
): Promise<GitHubRequestRow | null> {
	const { job } = run.ctx;
	const trigger = c.isHaruspex ? null : parseTrigger(c.body);
	if (!trigger || (await gitHubRequestByComment(job.id, c.id))) return null;
	const decision = await decideComment(run, repo, issue, c, trigger, now);
	const id = await insertGitHubRequest({
		jobId: job.id,
		repo,
		issueNumber: issue.number,
		commentId: c.id,
		commentUrl: c.url,
		verb: trigger.verb,
		notes: trigger.notes,
		state: decision.act ? 'queued' : 'ignored',
		reason: decision.act ? undefined : decision.reason,
		runId: run.ctx.runId
	});
	if (id === null) return null;
	const where = `${repo}#${issue.number}`;
	if (!decision.act) {
		run.counts.ignored++;
		// Strangers' comments aren't logged: anyone can write one.
		if (decision.reason !== 'not_owner') {
			run.checkLog.push(`- Ignored a request on ${where}: ${decision.reason}.`);
		}
		return null;
	}
	run.checkLog.push(`- Queued "${trigger.verb}" on ${where}.`);
	return getGitHubRequest(id);
}

/** Sort the new triggers in one repo's changed issues. Throws on a GitHub error. */
async function pollRepo(run: Run, repo: string, now: number): Promise<GitHubRequestRow[]> {
	const { job } = run.ctx;
	const cursor = await getGitHubRequestCursor(job.id, repo);
	const since = cursor === null ? job.created_at : cursor - POLL_OVERLAP_MS;
	const queued: GitHubRequestRow[] = [];
	for (const issue of await changedIssues(repo, since)) {
		throwIfAborted(run);
		const thread = await issueThread(repo, issue.number);
		for (const c of thread.comments) {
			const row = await sortComment(run, repo, issue, c, now);
			if (row) queued.push(row);
		}
	}
	return queued;
}

/** The Check stage: the rows to work, in comment order. */
async function check(run: Run): Promise<GitHubRequestRow[]> {
	const toWork = await resume(run);
	for (const { repo } of listedRepos(run.config)) {
		throwIfAborted(run);
		// Recorded before reading: anything newer is the next poll's.
		const now = Date.now();
		try {
			toWork.push(...(await pollRepo(run, repo, now)));
			await setGitHubRequestCursor(run.ctx.job.id, repo, now);
		} catch (e) {
			if (normalizeAbort(e).aborted) throw e;
			run.checkLog.push(`- Couldn't read ${repo}: ${errMessage(e)}. The next check tries again.`);
		}
	}
	const seen = new Set<number>();
	return toWork
		.filter((r) => !seen.has(r.id) && seen.add(r.id))
		.sort((a, b) => a.commentId - b.commentId);
}

/** The checks before anything is read: the config, the server, who we are. */
async function prepare(ctx: JobRunContext): Promise<Run> {
	const { job } = ctx;
	if (job.working_dir.trim()) {
		throw new Error('A GitHub requests job has no working directory. Clear it in the editor.');
	}
	const config = parseGitHubRequestsConfig(job.type_config);
	if (listedRepos(config).length === 0) throw new Error('This job lists no repositories.');
	const notice = serverNotice();
	if (notice) throw new Error(notice);
	return {
		ctx,
		config,
		owner: await ownerLogin(),
		host: await invoke<string>('system_host_name'),
		counts: { posted: 0, failed: 0, ignored: 0 },
		items: [],
		checkLog: [],
		workLog: [],
		sandbox: null
	};
}

/** Drop old finished rows, and any worktree or coding job one of them still had. */
async function prune(jobId: number): Promise<void> {
	try {
		const { worktrees, chainedJobIds } = await pruneGitHubRequests(jobId);
		for (const path of worktrees) {
			await removeJobWorktree(path).catch((e: unknown) =>
				console.warn('github_requests: worktree removal failed', errMessage(e))
			);
		}
		for (const id of chainedJobIds) await removeFixJob(id);
	} catch (e) {
		console.warn('github_requests: prune failed', errMessage(e));
	}
}

export async function runGitHubRequestsPipeline(ctx: JobRunContext): Promise<void> {
	void markRunStarted(ctx.runId, Date.now());
	const { start, finish } = stepMarkers(ctx);
	let step = CHECK;
	let run: Run | null = null;
	try {
		start(CHECK);
		run = await prepare(ctx);
		const toWork = await check(run);
		finish(CHECK, 'succeeded', run.checkLog.join('\n') || 'No new requests.', null);

		step = WORK;
		start(WORK);
		for (const row of toWork) await work(run, row);
		await sweepKeptWorktrees(run);
		await prune(ctx.job.id);
		await ctx.setResult({ items: run.items, ...run.counts });
		finish(WORK, 'succeeded', run.workLog.join('\n') || 'Nothing to do.', null);
		ctx.finalizeRun('succeeded', null);
	} catch (e) {
		const { aborted, msg } = normalizeAbort(e);
		const log = run && step === WORK ? run.workLog.join('\n') : null;
		finish(step, aborted ? 'cancelled' : 'failed', log || null, msg);
		ctx.finalizeRun(aborted ? 'cancelled' : 'failed', msg);
	} finally {
		ctx.onSettled();
	}
}
