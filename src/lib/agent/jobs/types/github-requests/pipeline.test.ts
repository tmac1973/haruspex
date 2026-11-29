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
vi.mock('#lib/github/requests.ts', () => ({
	ownerLogin: async () => 'Owner',
	changedIssues: async (repo: string, since: number) => gh.world.changedIssues(repo, since),
	issueThread: async (repo: string, n: number) => gh.world.thread(repo, n),
	postComment: async (repo: string, n: number, body: string, nonce: string) =>
		gh.world.post(repo, n, body, nonce),
	findPost: async (repo: string, n: number, nonce: string) =>
		gh.world.thread(repo, n).comments.find((c) => c.body.includes(`post:${nonce} `)) ?? null
}));

import { MAX_ATTEMPTS, POLL_OVERLAP_MS, runGitHubRequestsPipeline } from './pipeline';
import { claimMarker } from './trigger';
import { INVESTIGATE_TOOLS } from './prompt';
import { CREATED, harness, REPO, triggered, World, type HarnessOpts } from './pipeline.fixtures';

async function run(world: World, opts: HarnessOpts = {}) {
	gh.world = world;
	vi.mocked(invoke).mockImplementation(world.router());
	const { h, ctx } = harness(world, opts);
	await runGitHubRequestsPipeline(ctx);
	return h;
}

beforeEach(() => {
	vi.mocked(invoke).mockReset();
});

describe('GitHub requests pipeline', () => {
	it("claims the owner's trigger, investigates in a worktree, posts, and removes the worktree", async () => {
		const w = new World();
		const c = triggered(w);
		const h = await run(w);
		expect(h.finished).toEqual({ status: 'succeeded', error: null });

		const [claimPost, findings] = w.posts();
		expect(claimPost).toContain(claimMarker(c.id, w.row(c.id).claimNonce!));
		expect(claimPost).toContain('Picked up on `desk`');
		expect(findings).toContain('src/save.ts:42');
		expect(findings).toContain('Remote · test-model');

		const names = w.calls.map((x) => x[0]);
		expect(names).toEqual(['post', 'worktree_create', 'turn', 'worktree_remove', 'post']);
		const turn = h.turns[0];
		expect(turn.workingDir).toBe(`/home/me/r-worktrees/haruspex-r-7-1`);
		expect(turn.toolAllowlist).toEqual(INVESTIGATE_TOOLS);
		expect(turn.userMessage).toContain('look at save');

		const row = w.row(c.id);
		expect(row.state).toBe('posted');
		expect(row.worktree).toBeNull();
		expect(row.resultCommentUrl).toMatch(/#issuecomment-/);
		expect(h.result).toMatchObject({ posted: 1, failed: 0, items: [{ title: 'o/r#7' }] });
		expect(w.cursors.get(REPO)).toBeGreaterThan(CREATED);
	});

	it("stores a stranger's trigger as not_owner and posts nothing", async () => {
		const w = new World();
		const c = triggered(w, 'stranger');
		const h = await run(w);
		expect(w.row(c.id)).toMatchObject({ state: 'ignored', reason: 'not_owner' });
		expect(w.posts()).toEqual([]);
		expect(h.turns).toEqual([]);
	});

	it('skips a Haruspex comment that quotes a trigger', async () => {
		const w = new World();
		w.issue(7);
		w.comment(7, 'owner', '<!-- haruspex -->\n> /haruspex investigate\n/haruspex investigate');
		await run(w);
		expect(w.rows).toEqual([]);
	});

	it('leaves a request another computer claimed first', async () => {
		const w = new World();
		const c = triggered(w);
		w.comment(
			7,
			'owner',
			`<!-- haruspex -->\n${claimMarker(c.id, 'their-nonce')}\nPicked up`,
			CREATED + 2000
		);
		const h = await run(w);
		expect(w.row(c.id)).toMatchObject({ state: 'ignored', reason: 'claimed_elsewhere' });
		expect(w.posts()).toHaveLength(1);
		expect(h.turns).toEqual([]);
	});

	it("ignores a stranger's claim marker", async () => {
		const w = new World();
		const c = triggered(w);
		w.comment(7, 'stranger', `${claimMarker(c.id, 'fake')}`, CREATED + 2000);
		await run(w);
		expect(w.row(c.id).state).toBe('posted');
	});

	it('posts a resumed posting row without a new turn, and only once', async () => {
		const w = new World();
		w.issue(7);
		const row = w.add({
			commentId: 1,
			state: 'posting',
			resultText: 'Findings',
			claimedAt: CREATED + 5,
			postNonce: 'p1'
		});
		const h = await run(w);
		expect(h.turns).toEqual([]);
		expect(w.posts()).toEqual([expect.stringContaining('Findings')]);
		expect(w.rows[0].state).toBe('posted');

		// Cut off after the post landed: the next run finds it, posts nothing.
		w.rows[0].state = 'posting';
		w.calls = [];
		await run(w);
		expect(w.posts()).toEqual([]);
		expect(w.rows[0]).toMatchObject({ id: row.id, state: 'posted' });
	});

	it('queues one trigger under the daily limit and ignores the rest', async () => {
		const w = new World();
		w.add({ commentId: 1, state: 'posted', issueNumber: 1 });
		for (const n of [7, 8, 9]) {
			w.issue(n);
			w.comment(n, 'owner', '/haruspex investigate');
		}
		await run(w, { dailyLimit: 2 });
		const states = w.rows.slice(1).map((r) => [r.state, r.reason]);
		expect(states).toEqual([
			['posted', null],
			['ignored', 'daily_limit'],
			['ignored', 'daily_limit']
		]);
	});

	it('gives a resumed investigating row a new worktree', async () => {
		const w = new World();
		w.issue(7);
		w.add({
			commentId: 1,
			state: 'investigating',
			claimedAt: CREATED + 5,
			worktree: '/home/me/r-worktrees/haruspex-old'
		});
		await run(w);
		const wt = w.calls.filter((c) => c[0].startsWith('worktree_'));
		expect(wt.map((c) => [c[0], c[1].path ?? c[1].key])).toEqual([
			['worktree_remove', '/home/me/r-worktrees/haruspex-old'],
			['worktree_create', 'r-7-1'],
			['worktree_remove', '/home/me/r-worktrees/haruspex-r-7-1']
		]);
		expect(w.rows[0]).toMatchObject({ state: 'posted', attempts: 1 });
	});

	it('claims a resumed claiming row again when its claim never landed', async () => {
		const w = new World();
		w.issue(7);
		w.add({ commentId: 1, state: 'claiming', claimNonce: 'lost' });
		await run(w);
		expect(w.rows[0].claimNonce).not.toBe('lost');
		expect(w.rows[0].state).toBe('posted');
	});

	it('fails a request whose posts keep failing', async () => {
		const w = new World();
		triggered(w);
		w.failPosts = 1;
		await run(w);
		expect(w.rows[0]).toMatchObject({ state: 'claiming', reason: 'post_failed' });

		w.failPosts = 100;
		for (let i = 0; i <= MAX_ATTEMPTS; i++) await run(w);
		expect(w.rows[0]).toMatchObject({ state: 'failed', reason: 'post_failed' });
	});

	it('posts a failure note once the investigation has failed on every try', async () => {
		const w = new World();
		triggered(w);
		for (let i = 0; i <= MAX_ATTEMPTS + 1; i++)
			await run(w, { answer: new Error('model fell over\nstack') });
		expect(w.rows[0]).toMatchObject({ state: 'failed', reason: 'run_failed' });
		expect(w.posts().at(-1)).toBe("Couldn't finish: model fell over");
		expect(w.calls.filter((c) => c[0] === 'turn')).toHaveLength(MAX_ATTEMPTS + 1);
	});

	it('fails a request whose worktree could not be made', async () => {
		const w = new World();
		triggered(w);
		w.failWorktree = true;
		const h = await run(w);
		expect(w.rows[0]).toMatchObject({ state: 'failed', reason: 'worktree_failed' });
		expect(w.posts().at(-1)).toMatch(/^Couldn't finish: couldn't make a worktree: git broke/);
		expect(h.turns).toEqual([]);
	});

	it('fails a request whose checkout is not a clone of the repo', async () => {
		const w = new World();
		triggered(w);
		w.wrongCheckout = true;
		await run(w);
		expect(w.rows[0]).toMatchObject({ state: 'failed', reason: 'worktree_failed' });
	});

	it('moves the cursor only after a clean poll, and looks back past it', async () => {
		const w = new World();
		await run(w);
		expect(w.sinceAsked).toEqual([CREATED]);
		const first = w.cursors.get(REPO)!;

		w.changedIssues = () => {
			throw new Error('rate limited');
		};
		await run(w);
		expect(w.cursors.get(REPO)).toBe(first);

		// A trigger made before the last poll began, but after the job, still counts.
		w.changedIssues = World.prototype.changedIssues;
		w.issue(7, first - 1000);
		const c = w.comment(7, 'owner', '/haruspex investigate', first - 1000);
		await run(w);
		expect(w.sinceAsked.at(-1)).toBe(first - POLL_OVERLAP_MS);
		expect(w.row(c.id).state).toBe('posted');
	});

	it("ignores fix where the network sandbox doesn't work", async () => {
		const w = new World();
		const c = triggered(w, 'owner', '/haruspex fix it');
		await run(w);
		expect(w.row(c.id)).toMatchObject({ state: 'ignored', reason: 'fix_unsupported', verb: 'fix' });
	});

	it('refuses to run with a working directory', async () => {
		const w = new World();
		gh.world = w;
		vi.mocked(invoke).mockImplementation(w.router());
		const { h, ctx } = harness(w);
		(ctx.job as { working_dir: string }).working_dir = '/x';
		await runGitHubRequestsPipeline(ctx);
		expect(h.finished?.status).toBe('failed');
	});
});
