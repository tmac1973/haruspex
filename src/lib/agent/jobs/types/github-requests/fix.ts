/**
 * `/haruspex fix`, after the claim. Each stage is a row state, so a run cut
 * off anywhere picks up at that stage.
 *
 * - `planning_fix`: a worktree on the request's branch, and a read-only turn
 *   that writes a one-phase plan with a Checks block into it.
 * - `fixing`: a confined autonomous-coding job carries the plan out. This
 *   run moves on; each later Check reads that job's latest run.
 * - `verifying`: Haruspex runs the plan's Checks itself, network off.
 * - `pushing`: the guarded push, then a draft pull request (or, for a
 *   follow-up, the open one), then the comment to post.
 *
 * A failed fix keeps its worktree, so the card can open it in Code; a week
 * later the sweep removes it.
 */
import { invoke } from '@tauri-apps/api/core';
import { errMessage, normalizeAbort } from '#lib/utils/error.ts';
import { issueThread, openDraftPr, pullRequestState } from '#lib/github/requests.ts';
import { branchJobWorktree, pushJobWorktree, removeJobWorktree } from '#lib/code/jobWorktree.ts';
import {
	gitHubIssueRequests,
	listGitHubRequests,
	type GitHubRequestRow
} from '#lib/stores/githubRequests.ts';
import { parseGuidedPlan } from '#lib/agent/jobs/types/autonomous-coding/planParse.ts';
import {
	fenceFor,
	FIX_PLAN_DIR,
	FIX_PLAN_FILE,
	FIX_PLAN_PROMPT,
	fixPlanMessage,
	INVESTIGATE_TOOLS,
	planGoal,
	unwrapPlan
} from '#lib/agent/jobs/types/github-requests/prompt.ts';
import { checksBlock, runChecks } from '#lib/agent/jobs/types/github-requests/checks.ts';
import {
	createFixJob,
	fixJobExists,
	latestFixRun
} from '#lib/agent/jobs/types/github-requests/fixJob.ts';
import {
	fail,
	label,
	makeWorktree,
	patch,
	postFailure,
	postNote,
	setState,
	shortError,
	WORK,
	type Run
} from '#lib/agent/jobs/types/github-requests/run.ts';

/** A coding run still going this long after the row entered `fixing` is stopped. */
export const FIX_TIMEOUT_MS = 6 * 60 * 60 * 1000;
/** A failed fix's worktree is kept this long. */
export const KEEP_FAILED_MS = 7 * 24 * 60 * 60 * 1000;
/** The most rows the sweep looks at. */
const SWEEP_ROWS = 500;

const PLAN_PATH = `${FIX_PLAN_DIR}/${FIX_PLAN_FILE}`;

/** The fix plan, read back from the worktree. */
function readPlan(row: GitHubRequestRow): Promise<string> {
	return invoke<string>('fs_read_text_full', { workdir: row.worktree, relPath: PLAN_PATH });
}

// ── Branch ──────────────────────────────────────────────────────────────

/** The latest earlier row of this issue whose pull request is still open, if any. */
async function openPrRow(
	row: GitHubRequestRow,
	rows: GitHubRequestRow[]
): Promise<GitHubRequestRow | null> {
	const prior = rows
		.filter((r) => r.id !== row.id && r.prNumber !== null && r.branch)
		.sort((a, b) => b.id - a.id)[0];
	if (!prior) return null;
	return (await pullRequestState(row.repo, prior.prNumber!)) === 'open' ? prior : null;
}

/** Remove the kept worktree another row of this issue has `branch` checked out in. */
async function freeBranch(rows: GitHubRequestRow[], row: GitHubRequestRow, branch: string) {
	for (const r of rows) {
		if (r.id === row.id || r.branch !== branch || !r.worktree) continue;
		await removeJobWorktree(r.worktree);
		await patch(r, { worktree: '' });
	}
}

/**
 * Make the worktree and check out the request's branch: the open pull
 * request's branch for a follow-up, else `haruspex/issue-<N>`, or
 * `haruspex/issue-<N>-<row id>` when that name is taken. Null when it failed.
 */
async function branch(run: Run, row: GitHubRequestRow): Promise<GitHubRequestRow | null> {
	const rows = await gitHubIssueRequests(run.ctx.job.id, row.repo, row.issueNumber);
	const prior = await openPrRow(row, rows);
	const made = await makeWorktree(run, row);
	if (!made) return null;
	const { wt } = made;
	row = made.row;
	let name: string;
	let baseRef: string;
	try {
		if (prior) {
			name = prior.branch!;
			baseRef = `origin/${name}`;
			if (wt.localHaruspexBranches.includes(name)) await freeBranch(rows, row, name);
		} else {
			const plain = `haruspex/issue-${row.issueNumber}`;
			const taken =
				wt.remoteHaruspexBranches.includes(plain) || wt.localHaruspexBranches.includes(plain);
			name = taken ? `${plain}-${row.id}` : plain;
			baseRef = `origin/${wt.defaultBranch}`;
		}
		await branchJobWorktree(row.worktree!, name, baseRef);
	} catch (e) {
		await postFailure(run, row, `couldn't make the branch: ${errMessage(e)}`);
		await fail(run, row, 'worktree_failed', errMessage(e));
		return null;
	}
	return patch(row, {
		branch: name,
		baseRef,
		...(prior ? { prNumber: prior.prNumber!, prUrl: prior.prUrl ?? '' } : {})
	});
}

// ── Plan ────────────────────────────────────────────────────────────────

/** Why a plan can't be used, or null. Exported for the tests. */
export function planProblem(plan: string): string | null {
	if (!parseGuidedPlan([{ name: FIX_PLAN_FILE, content: plan }])) {
		return 'the plan has no "# Phase 01 — <title>" heading';
	}
	if (!checksBlock(plan)) return 'the plan has no Checks block';
	return null;
}

/**
 * Branch, plan, and make the coding job. The row in `fixing`, or null when
 * it failed (and is retried by the next Check, when it was the plan).
 */
async function planFix(run: Run, row: GitHubRequestRow): Promise<GitHubRequestRow | null> {
	const { ctx } = run;
	const branched = await branch(run, row);
	if (!branched) return null;
	row = branched;
	try {
		const thread = await issueThread(row.repo, row.issueNumber);
		const result = await ctx.runJobTurn({
			systemPrompt: FIX_PLAN_PROMPT,
			userMessage: fixPlanMessage(row.repo, row.notes, thread, row.commentId),
			contextSize: ctx.contextSize(),
			toolAllowlist: INVESTIGATE_TOOLS,
			interactive: false,
			workingDir: row.worktree!,
			turnKind: 'github_requests.plan_fix',
			...ctx.buildStreamCallbacks(WORK)
		});
		const plan = unwrapPlan(result.finalText);
		const problem = planProblem(plan);
		if (problem) throw new Error(problem);
		await invoke('fs_write_text', {
			workdir: row.worktree,
			relPath: PLAN_PATH,
			content: `${plan}\n`,
			overwrite: true
		});
		const jobId = await createFixJob(ctx.job, ctx.runId, row);
		return await setState(row, 'fixing', { chainedJobId: jobId, resultText: '', reason: '' });
	} catch (e) {
		const { aborted, msg } = normalizeAbort(e);
		if (aborted) throw e;
		await patch(row, { reason: 'run_failed', resultText: shortError(msg) });
		run.workLog.push(`- ${label(row)}: the fix plan failed (${msg}); it will be retried.`);
		return null;
	}
}

// ── Fix ─────────────────────────────────────────────────────────────────

/** Start the row's coding job. The row stays in `fixing` for later Checks. */
async function startFix(run: Run, row: GitHubRequestRow): Promise<void> {
	const jobId = row.chainedJobId;
	if (jobId === null || !(await fixJobExists(jobId))) {
		await postFailure(run, row, 'the coding job was deleted');
		await fail(run, row, 'run_failed', 'the coding job was deleted');
		return;
	}
	const runId = await run.ctx.startChainedRun(jobId);
	if (runId === null) {
		await postFailure(run, row, "the coding job couldn't start");
		await fail(run, row, 'run_failed', "the coding job couldn't start");
		return;
	}
	run.workLog.push(`- ${label(row)}: started the fix (job ${jobId}, run ${runId}).`);
}

/**
 * What a Check makes of a `fixing` row: leave it while its coding run goes
 * (`wait`), start that run again (`restart`, which counts a try), go on to
 * the checks (the row, now `verifying`), or it has failed (`done`).
 */
export async function settleFixing(
	run: Run,
	row: GitHubRequestRow
): Promise<'wait' | 'restart' | 'done' | GitHubRequestRow> {
	const jobId = row.chainedJobId;
	if (jobId === null || !(await fixJobExists(jobId))) {
		await postFailure(run, row, 'the coding job was deleted');
		await fail(run, row, 'run_failed', 'the coding job was deleted');
		return 'done';
	}
	const last = await latestFixRun(jobId);
	// No run (a stop before it started), or one the app closed under.
	if (!last || last.status === 'interrupted') return 'restart';
	if (last.status === 'queued' || last.status === 'running' || last.status === 'needs_input') {
		if (Date.now() - row.stateAt <= FIX_TIMEOUT_MS) return 'wait';
		await run.ctx.cancelRun(last.id, jobId);
		await postFailure(run, row, 'the coding run took more than 6 hours, so it was stopped');
		await fail(run, row, 'run_failed', 'the coding run ran too long');
		return 'done';
	}
	if (last.status === 'succeeded') return setState(row, 'verifying', { reason: '' });
	const why = last.error ? `${last.status}: ${last.error}` : last.status;
	await postFailure(run, row, `the coding run ${why}`);
	await fail(run, row, 'run_failed', `the coding run ${last.status}`);
	return 'done';
}

// ── Verify ──────────────────────────────────────────────────────────────

/** Run the plan's checks. The row in `pushing`, or null when they failed. */
async function verify(run: Run, row: GitHubRequestRow): Promise<GitHubRequestRow | null> {
	const block = checksBlock(await readPlan(row));
	if (!block) {
		await postFailure(run, row, 'the plan lost its Checks block');
		await fail(run, row, 'verify_failed', 'no checks to run');
		return null;
	}
	const result = await runChecks(row.worktree!, block);
	if (result.ok) return setState(row, 'pushing', { reason: '' });
	const fence = fenceFor(result.tail);
	await postNote(
		run,
		row,
		[
			"Couldn't finish: the checks failed, so nothing was pushed.",
			'',
			`${fence}text`,
			result.tail,
			fence
		].join('\n')
	);
	await fail(run, row, 'verify_failed', 'the checks failed');
	return null;
}

// ── Push and open ───────────────────────────────────────────────────────

function prBody(row: GitHubRequestRow, goal: string, subjects: string[]): string {
	return [
		`Fixes #${row.issueNumber}`,
		...(goal ? ['', goal] : []),
		...(subjects.length ? ['', ...subjects.map((s) => `- ${s}`)] : []),
		'',
		`Made by Haruspex from ${row.commentUrl}. Build and tests ran with the network off.`
	].join('\n');
}

/** Push, open the draft pull request when there is none, and set the comment to post. */
async function pushAndOpen(run: Run, row: GitHubRequestRow): Promise<GitHubRequestRow | null> {
	const branchName = row.branch!;
	let subjects: string[];
	try {
		const pushed = await pushJobWorktree(
			row.worktree!,
			branchName,
			row.issueNumber,
			row.baseRef!,
			row.repo
		);
		subjects = pushed.commitSubjects;
	} catch (e) {
		await postFailure(run, row, `the push failed: ${errMessage(e)}`);
		await fail(run, row, 'push_failed', errMessage(e));
		return null;
	}
	const followUp = row.baseRef === `origin/${branchName}`;
	if (row.prNumber === null) {
		const base = row.baseRef!.replace(/^origin\//, '');
		try {
			const [thread, plan] = await Promise.all([
				issueThread(row.repo, row.issueNumber),
				readPlan(row)
			]);
			const pr = await openDraftPr(row.repo, {
				head: branchName,
				base,
				title: `Fix #${row.issueNumber}: ${thread.issue.title}`,
				body: prBody(row, planGoal(plan), subjects)
			});
			row = await patch(row, { prNumber: pr.number, prUrl: pr.url });
		} catch (e) {
			const compare = `https://github.com/${row.repo}/compare/${base}...${branchName}`;
			await postNote(
				run,
				row,
				`Couldn't finish: pushed \`${branchName}\` but couldn't open the pull request (${shortError(errMessage(e))}). Compare: ${compare}`
			);
			await fail(run, row, 'pr_failed', errMessage(e));
			return null;
		}
	}
	const n = subjects.length;
	const text = !followUp
		? `Opened ${row.prUrl}.`
		: n > 0
			? `Added ${n} commit${n === 1 ? '' : 's'} to ${row.prUrl}.`
			: `Updated ${row.prUrl}.`;
	return setState(row, 'posting', { resultText: text, reason: '' });
}

/**
 * Take a fix row through the stages it is ready for. The row in `posting`
 * when it got that far; null when it stopped (failed, or waiting for its
 * coding run, which goes on after this run). Any other row comes back as it is.
 */
export async function runFixStages(
	run: Run,
	row: GitHubRequestRow
): Promise<GitHubRequestRow | null> {
	let next: GitHubRequestRow | null = row;
	if (next.state === 'planning_fix') next = await planFix(run, next);
	if (next?.state === 'fixing') {
		await startFix(run, next);
		return null;
	}
	if (next?.state === 'verifying') next = await verify(run, next);
	if (next?.state === 'pushing') next = await pushAndOpen(run, next);
	return next;
}

// ── Sweep ───────────────────────────────────────────────────────────────

/** Remove the worktrees failed fixes kept for more than a week. */
export async function sweepKeptWorktrees(run: Run): Promise<void> {
	try {
		const now = Date.now();
		for (const row of await listGitHubRequests(run.ctx.job.id, SWEEP_ROWS)) {
			if (row.state !== 'failed' || !row.worktree || now - row.updatedAt < KEEP_FAILED_MS) {
				continue;
			}
			await removeJobWorktree(row.worktree);
			await patch(row, { worktree: '' });
		}
	} catch (e) {
		console.warn('github_requests: worktree sweep failed', errMessage(e));
	}
}
