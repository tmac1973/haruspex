import { invoke } from '@tauri-apps/api/core';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invokeRouter } from '#lib/testing/invoke.ts';
import type { JobRunContext } from '#lib/agent/jobs/types/types.ts';
import type { JobWithSteps } from '#lib/stores/jobs.svelte.ts';
import type { GitHubRequestRow, NewGitHubRequest } from '#lib/stores/githubRequests.ts';
import type { IssueThread, ThreadComment } from '#lib/github/requests.ts';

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

const REPO = 'o/r';
const CREATED = Date.now() - 60 * 60 * 1000;
const CHECKOUT = '/home/me/r';

interface Comment {
	repo: string;
	issue: number;
	id: number;
	author: string;
	body: string;
	createdAt: number;
	updatedAt: number;
}

/** GitHub, the github_requests table and git, in memory. */
class World {
	issues: { repo: string; number: number; updatedAt: number }[] = [];
	comments: Comment[] = [];
	rows: GitHubRequestRow[] = [];
	cursors = new Map<string, number>();
	calls: Array<[string, Record<string, unknown>]> = [];
	nextComment = 1000;
	/** Posts that fail before landing. */
	failPosts = 0;
	failWorktree = false;
	wrongCheckout = false;
	sinceAsked: number[] = [];

	issue(number: number, updatedAt = Date.now()): void {
		this.issues.push({ repo: REPO, number, updatedAt });
	}

	comment(issue: number, author: string, body: string, at = CREATED + 1000): Comment {
		const c = {
			repo: REPO,
			issue,
			id: this.nextComment++,
			author,
			body,
			createdAt: at,
			updatedAt: at
		};
		this.comments.push(c);
		return c;
	}

	changedIssues(repo: string, since: number) {
		this.sinceAsked.push(since);
		return this.issues
			.filter((i) => i.repo === repo && i.updatedAt >= since)
			.map((i) => ({
				number: i.number,
				title: `Issue ${i.number}`,
				updatedAt: i.updatedAt,
				isPullRequest: false
			}));
	}

	thread(repo: string, n: number): IssueThread {
		const comments: ThreadComment[] = this.comments
			.filter((c) => c.repo === repo && c.issue === n)
			.map((c) => ({
				id: c.id,
				author: c.author,
				body: c.body,
				createdAt: c.createdAt,
				updatedAt: c.updatedAt,
				url: `https://github.com/${repo}/issues/${n}#issuecomment-${c.id}`,
				isHaruspex: c.body.includes('<!-- haruspex')
			}));
		return {
			issue: {
				number: n,
				title: `Issue ${n}`,
				body: 'It breaks.',
				author: 'someone',
				labels: [],
				url: '',
				state: 'open'
			},
			comments
		};
	}

	post(repo: string, n: number, body: string, nonce: string) {
		this.calls.push(['post', { body }]);
		if (this.failPosts > 0) {
			this.failPosts--;
			throw new Error('GitHub is down');
		}
		const c = this.comment(
			n,
			'owner',
			`<!-- haruspex -->\n<!-- haruspex post:${nonce} -->\n${body}`,
			Date.now()
		);
		return { id: c.id, url: `https://github.com/${repo}/issues/${n}#issuecomment-${c.id}` };
	}

	posts(): string[] {
		return this.calls.filter((c) => c[0] === 'post').map((c) => c[1].body as string);
	}

	row(commentId: number): GitHubRequestRow {
		return this.rows.find((r) => r.commentId === commentId) as GitHubRequestRow;
	}

	add(r: Partial<GitHubRequestRow> & { commentId: number; state: string }): GitHubRequestRow {
		const row: GitHubRequestRow = {
			id: this.rows.length + 1,
			jobId: 1,
			repo: REPO,
			issueNumber: 7,
			commentUrl: '',
			verb: 'investigate',
			notes: '',
			reason: null,
			claimNonce: null,
			claimCommentId: null,
			postNonce: null,
			resultText: null,
			resultCommentUrl: null,
			prNumber: null,
			prUrl: null,
			branch: null,
			baseRef: null,
			worktree: null,
			runId: null,
			chainedJobId: null,
			attempts: 0,
			createdAt: Date.now(),
			claimedAt: null,
			stateAt: Date.now(),
			updatedAt: Date.now(),
			...r
		};
		this.rows.push(row);
		return row;
	}

	router() {
		const finished = ['posted', 'pr_opened', 'failed', 'ignored'];
		return invokeRouter({
			system_host_name: 'desk',
			code_checkout_find: (a) => (this.wrongCheckout ? null : (a?.roots as string[])[0]),
			job_worktree_create: (a) => {
				this.calls.push(['worktree_create', a ?? {}]);
				if (this.failWorktree) throw new Error('git broke');
				return {
					path: `/home/me/r-worktrees/haruspex-${String(a?.key)}`,
					baseCommit: 'abc',
					defaultBranch: 'main',
					linked: [],
					remoteHaruspexBranches: [],
					localHaruspexBranches: [],
					warning: null
				};
			},
			job_worktree_remove: (a) => {
				this.calls.push(['worktree_remove', a ?? {}]);
				return null;
			},
			db_github_requests_get: (a) => this.rows.find((r) => r.id === a?.id) ?? null,
			db_github_requests_insert: (a) => {
				const row = a?.row as NewGitHubRequest;
				if (this.rows.some((r) => r.jobId === row.jobId && r.commentId === row.commentId))
					return null;
				return this.add({ ...row, reason: row.reason ?? null, runId: row.runId ?? null }).id;
			},
			db_github_requests_update: (a) => {
				const row = this.rows.find((r) => r.id === a?.id) as GitHubRequestRow;
				for (const [k, v] of Object.entries(a?.patch as Record<string, unknown>)) {
					if (v === undefined) continue;
					(row as unknown as Record<string, unknown>)[k] = v === '' ? null : v;
				}
				return null;
			},
			db_github_requests_open: (a) =>
				this.rows
					.filter((r) => r.jobId === a?.jobId && !finished.includes(r.state))
					.map((r) => ({ ...r })),
			db_github_requests_by_comment: (a) =>
				this.rows.find((r) => r.jobId === a?.jobId && r.commentId === a?.commentId) ?? null,
			db_github_requests_count_since: (a) =>
				this.rows.filter((r) => r.createdAt >= (a?.sinceMs as number) && r.state !== 'ignored')
					.length,
			db_github_requests_active_for_issue: (a) =>
				this.rows.some(
					(r) =>
						r.repo === a?.repo && r.issueNumber === a?.issueNumber && !finished.includes(r.state)
				),
			db_github_requests_prune: { chainedJobIds: [], worktrees: [] },
			db_github_request_cursor_get: (a) => this.cursors.get(a?.repo as string) ?? null,
			db_github_request_cursor_set: (a) => {
				this.cursors.set(a?.repo as string, a?.polledAt as number);
				return null;
			}
		});
	}
}

function harness(world: World, opts: { answer?: string | Error; dailyLimit?: number | null } = {}) {
	const h = {
		turns: [] as Array<Record<string, unknown>>,
		finished: null as { status: string; error: string | null } | null,
		result: undefined as Record<string, unknown> | undefined
	};
	const job = {
		id: 1,
		name: 'GitHub requests',
		working_dir: '',
		created_at: CREATED,
		type_config: JSON.stringify({
			repos: [{ repo: REPO, checkout: CHECKOUT }],
			dailyLimit: opts.dailyLimit === undefined ? 5 : opts.dailyLimit
		})
	} as unknown as JobWithSteps;
	const ctx = {
		job,
		runId: 5,
		abort: new AbortController(),
		trigger: 'github',
		runJobTurn: vi.fn(async (o: Record<string, unknown>) => {
			h.turns.push(o);
			world.calls.push(['turn', o]);
			if (opts.answer instanceof Error) throw opts.answer;
			const text = opts.answer ?? 'It happens in `src/save.ts:42`.';
			return { finalText: text, rawText: text };
		}),
		patchStep: () => {},
		buildStreamCallbacks: () => ({}),
		setCurrentStepIndex: () => {},
		liveStepIndex: () => 0,
		stepAuthored: () => '',
		isLive: () => true,
		contextSize: () => 8192,
		visionSupported: () => false,
		describeModel: () => ({ label: 'Remote · test-model', vision: false, contextSize: 8192 }),
		finalizeRun: (status: string, error: string | null) => (h.finished = { status, error }),
		onSettled: () => {},
		startChainedRun: async () => null,
		setResult: async (v: unknown) => {
			h.result = v as Record<string, unknown>;
		}
	} as unknown as JobRunContext;
	return { h, ctx };
}

async function run(world: World, opts: Parameters<typeof harness>[1] = {}) {
	gh.world = world;
	vi.mocked(invoke).mockImplementation(world.router());
	const { h, ctx } = harness(world, opts);
	await runGitHubRequestsPipeline(ctx);
	return h;
}

/** An issue with one trigger from `author`. */
function triggered(
	w: World,
	author = 'owner',
	body = '/haruspex investigate look at save',
	issue = 7
) {
	w.issue(issue);
	return w.comment(issue, author, body);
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

	it('ignores fix as an unknown verb for now', async () => {
		const w = new World();
		const c = triggered(w, 'owner', '/haruspex fix it');
		await run(w);
		expect(w.row(c.id)).toMatchObject({ state: 'ignored', reason: 'unknown_verb', verb: 'fix' });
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
