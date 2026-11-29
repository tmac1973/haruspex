import { invoke } from '@tauri-apps/api/core';
import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);
vi.mock('#lib/stores/jobRuns.svelte.ts', () => ({
	markRunStarted: vi.fn(async () => {}),
	markRunStepStarted: vi.fn(async () => {}),
	markRunStepFinished: vi.fn(async () => {})
}));
const gh = vi.hoisted(() => ({ world: null as unknown as World }));
vi.mock('#lib/home/github.ts', async (orig) => ({
	...(await orig<object>()),
	serverNotice: () => null
}));
vi.mock('#lib/stores/jobs.svelte.ts', async (orig) => ({
	...(await orig<object>()),
	createJob: async (input: { name: string; working_dir: string; type_config: string | null }) =>
		gh.world.createJob(input),
	getJob: async (id: number) => gh.world.jobs.find((j) => j.id === id) ?? null,
	deleteJob: async (id: number) => {
		gh.world.jobs = gh.world.jobs.filter((j) => j.id !== id);
		return true;
	}
}));
vi.mock('#lib/github/requests.ts', () => ({
	ownerLogin: async () => 'Owner',
	changedIssues: async (repo: string, since: number) => gh.world.changedIssues(repo, since),
	issueThread: async (repo: string, n: number) => gh.world.thread(repo, n),
	postComment: async (repo: string, n: number, body: string, nonce: string) =>
		gh.world.post(repo, n, body, nonce),
	findPost: async (repo: string, n: number, nonce: string) =>
		gh.world.thread(repo, n).comments.find((c) => c.body.includes(`post:${nonce} `)) ?? null,
	openDraftPr: async (
		repo: string,
		pr: { head: string; base: string; title: string; body: string }
	) => gh.world.openDraftPr(repo, pr),
	pullRequestState: async () => gh.world.prState
}));

import { MAX_ATTEMPTS, runGitHubRequestsPipeline } from './pipeline';
import { FIX_TIMEOUT_MS, KEEP_FAILED_MS } from './fix';
import { CHECKS_TIMEOUT_SECS } from './checks';
import { harness, triggered, World, type HarnessOpts } from './pipeline.fixtures';

const PLAN = [
	'# Phase 01 — Stop the crash on save',
	'',
	'## Goal',
	'',
	'Saving twice frees the buffer, so the second save crashes.',
	'',
	'## Steps',
	'',
	'### Step 1 — Keep the buffer',
	'',
	'Change `src/save.ts`.',
	'',
	'## Checks',
	'',
	'```sh',
	'npm test',
	'```'
].join('\n');

const WT = (id: number) => `/home/me/r-worktrees/haruspex-r-7-${id}`;
const PR = 'https://github.com/o/r/pull/50';

async function run(world: World, opts: HarnessOpts = {}) {
	gh.world = world;
	vi.mocked(invoke).mockImplementation(world.router());
	const { h, ctx } = harness(world, { plan: PLAN, ...opts });
	await runGitHubRequestsPipeline(ctx);
	return h;
}

function fixWorld(): World {
	const w = new World();
	w.sandbox = true;
	return w;
}

/** A fix trigger, run up to its coding run. */
async function started(w: World, body = '/haruspex fix it') {
	const c = triggered(w, 'owner', body);
	const h = await run(w);
	return { c, h, row: () => w.row(c.id) };
}

const names = (w: World) => w.calls.map((x) => x[0]);
const call = (w: World, name: string) => w.calls.find((x) => x[0] === name)?.[1];

beforeEach(() => {
	vi.mocked(invoke).mockReset();
});

describe('GitHub requests: fix', () => {
	it('plans, starts a confined coding job, then checks, pushes, opens a draft PR and comments', async () => {
		const w = fixWorld();
		const { h, row } = await started(w);
		expect(w.posts()[0]).toContain('Working on a fix.');
		expect(row()).toMatchObject({
			state: 'fixing',
			branch: 'haruspex/issue-7',
			baseRef: 'origin/main',
			worktree: WT(1),
			chainedJobId: 300
		});
		expect(call(w, 'branch')).toMatchObject({
			path: WT(1),
			branch: 'haruspex/issue-7',
			from: 'origin/main'
		});
		expect(h.turns[0]).toMatchObject({ turnKind: 'github_requests.plan_fix', workingDir: WT(1) });
		expect(w.files.get(`${WT(1)}/.haruspex-request/phase-01-fix.md`)).toContain('## Checks');
		const job = w.jobs[0];
		expect(job.working_dir).toBe(WT(1));
		expect(JSON.parse(job.type_config)).toMatchObject({
			confined: true,
			create_branch: false,
			plan_dir: '.haruspex-request'
		});
		expect(h.chained).toEqual([300]);

		w.jobRun(300, 'succeeded');
		w.calls = [];
		const h2 = await run(w);
		expect(names(w)).toEqual(['checks', 'push', 'open_pr', 'post', 'worktree_remove']);
		expect(call(w, 'checks')).toMatchObject({
			cwd: WT(1),
			sandbox: 'NoNetwork',
			timeoutSecs: CHECKS_TIMEOUT_SECS,
			command: "sh -e -c 'npm test'"
		});
		expect(call(w, 'push')).toMatchObject({
			path: WT(1),
			branch: 'haruspex/issue-7',
			issue: 7,
			baseRef: 'origin/main',
			repo: 'o/r'
		});
		const pr = call(w, 'open_pr') as Record<string, string>;
		expect(pr).toMatchObject({ head: 'haruspex/issue-7', base: 'main', title: 'Fix #7: Issue 7' });
		expect(pr.body).toContain('Fixes #7');
		expect(pr.body).toContain('Saving twice frees the buffer');
		expect(pr.body).toContain('- fix: stop the crash on save');
		expect(pr.body).toContain('network off');
		expect(w.posts().at(-1)).toContain(`Opened ${PR}.`);
		expect(w.posts().at(-1)).toContain('with the network off');
		expect(row()).toMatchObject({ state: 'pr_opened', prNumber: 50, prUrl: PR, worktree: null });
		expect(h2.result).toMatchObject({ posted: 1, items: [{ url: PR }] });
	});

	it('fails a failing check without pushing, and keeps the worktree', async () => {
		const w = fixWorld();
		const { row } = await started(w);
		w.jobRun(300, 'succeeded');
		w.checks = { exit_code: 1, stdout: 'FAIL save.test.ts', stderr: '', killed: false };
		await run(w);
		expect(names(w)).not.toContain('push');
		expect(row()).toMatchObject({ state: 'failed', reason: 'verify_failed', worktree: WT(1) });
		expect(w.posts().at(-1)).toContain('the checks failed');
		expect(w.posts().at(-1)).toContain('FAIL save.test.ts');
	});

	it('fails when the coding run failed, quoting its error', async () => {
		const w = fixWorld();
		const { row } = await started(w);
		w.jobRun(300, 'failed', 'model went away');
		await run(w);
		expect(row()).toMatchObject({ state: 'failed', reason: 'run_failed', worktree: WT(1) });
		expect(w.posts().at(-1)).toContain('model went away');
	});

	it('fails a refused push and keeps the worktree', async () => {
		const w = fixWorld();
		const { row } = await started(w);
		w.jobRun(300, 'succeeded');
		w.failPush = 'push_rejected: [rejected]';
		await run(w);
		expect(names(w)).not.toContain('open_pr');
		expect(row()).toMatchObject({ state: 'failed', reason: 'push_failed', worktree: WT(1) });
	});

	it('gives a compare link when the pull request cannot be opened', async () => {
		const w = fixWorld();
		const { row } = await started(w);
		w.jobRun(300, 'succeeded');
		w.failPr = true;
		await run(w);
		expect(row()).toMatchObject({ state: 'failed', reason: 'pr_failed' });
		expect(w.posts().at(-1)).toContain('https://github.com/o/r/compare/main...haruspex/issue-7');
	});

	it('adds a follow-up to the open pull request, on its branch', async () => {
		const w = fixWorld();
		w.add({
			commentId: 1,
			state: 'pr_opened',
			verb: 'fix',
			prNumber: 50,
			prUrl: PR,
			branch: 'haruspex/issue-7'
		});
		const { row } = await started(w, '/haruspex fix also the second save');
		expect(call(w, 'branch')).toMatchObject({
			branch: 'haruspex/issue-7',
			from: 'origin/haruspex/issue-7'
		});
		expect(row()).toMatchObject({ prNumber: 50, prUrl: PR });

		w.jobRun(300, 'succeeded');
		await run(w);
		expect(names(w)).not.toContain('open_pr');
		expect(call(w, 'push')).toMatchObject({ baseRef: 'origin/haruspex/issue-7' });
		expect(w.posts().at(-1)).toContain(`Added 1 commit to ${PR}.`);
		expect(row().state).toBe('pr_opened');
	});

	it('uses a new branch name after a merged fix', async () => {
		const w = fixWorld();
		w.prState = 'merged';
		w.remoteBranches = ['haruspex/issue-7'];
		w.add({
			commentId: 1,
			state: 'pr_opened',
			verb: 'fix',
			prNumber: 50,
			prUrl: PR,
			branch: 'haruspex/issue-7'
		});
		const { row } = await started(w);
		expect(row()).toMatchObject({ branch: 'haruspex/issue-7-2', baseRef: 'origin/main' });
		expect(row().prNumber).toBeNull();
	});

	it("uses a new branch name while a failed fix's kept worktree holds the plain one", async () => {
		const w = fixWorld();
		w.localBranches = ['haruspex/issue-7'];
		const { row } = await started(w);
		expect(row().branch).toBe('haruspex/issue-7-1');
	});

	it('ignores a second request on the issue while the fix runs', async () => {
		const w = fixWorld();
		const { row } = await started(w);
		w.jobRun(300, 'running');
		const again = w.comment(7, 'owner', '/haruspex investigate', Date.now());
		await run(w);
		expect(w.row(again.id)).toMatchObject({ state: 'ignored', reason: 'issue_busy' });
		expect(row()).toMatchObject({ state: 'fixing', attempts: 0 });
	});

	it('leaves a running fix alone, then stops it after 6 hours', async () => {
		const w = fixWorld();
		const { row } = await started(w);
		w.jobRun(300, 'running');
		for (let i = 0; i < MAX_ATTEMPTS + 2; i++) await run(w);
		expect(row()).toMatchObject({ state: 'fixing', attempts: 0 });

		row().stateAt = Date.now() - FIX_TIMEOUT_MS - 1000;
		const h = await run(w);
		expect(h.cancelled).toEqual([1000]);
		expect(row()).toMatchObject({ state: 'failed', reason: 'run_failed', worktree: WT(1) });
		expect(w.posts().at(-1)).toContain('more than 6 hours');
	});

	it('starts the coding run again when it never started, counting a try', async () => {
		const w = fixWorld();
		const { row } = await started(w);
		const h = await run(w);
		expect(h.chained).toEqual([300]);
		expect(row()).toMatchObject({ state: 'fixing', attempts: 1 });
	});

	it('retries a plan with no Checks block, then gives up keeping the worktree', async () => {
		const w = fixWorld();
		const c = triggered(w, 'owner', '/haruspex fix it');
		const plan = PLAN.slice(0, PLAN.indexOf('## Checks'));
		await run(w, { plan });
		expect(w.row(c.id)).toMatchObject({ state: 'planning_fix', reason: 'run_failed' });
		expect(w.jobs).toEqual([]);
		for (let i = 0; i < MAX_ATTEMPTS; i++) await run(w, { plan });
		await run(w, { plan });
		expect(w.row(c.id)).toMatchObject({ state: 'failed', reason: 'run_failed' });
		expect(w.row(c.id).worktree).not.toBeNull();
		expect(w.posts().at(-1)).toContain('no Checks block');
	});

	it("removes a failed fix's worktree after a week", async () => {
		const w = fixWorld();
		const now = Date.now();
		const old = w.add({
			commentId: 1,
			state: 'failed',
			verb: 'fix',
			worktree: '/wt/old',
			updatedAt: now - KEEP_FAILED_MS - 1000
		});
		const fresh = w.add({ commentId: 2, state: 'failed', verb: 'fix', worktree: '/wt/new' });
		w.issue(7);
		await run(w);
		expect(w.calls.filter((x) => x[0] === 'worktree_remove').map((x) => x[1].path)).toEqual([
			'/wt/old'
		]);
		expect(w.row(old.commentId).worktree).toBeNull();
		expect(w.row(fresh.commentId).worktree).toBe('/wt/new');
	});
});
