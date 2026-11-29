/**
 * The in-memory GitHub, github_requests table, git and jobs that the
 * pipeline tests run against. Each test file mocks the modules and points
 * them here.
 */
import { vi } from 'vitest';
import { invokeRouter, type InvokeRoute } from '#lib/testing/invoke.ts';
import type { JobRunContext } from '#lib/agent/jobs/types/types.ts';
import type { JobWithSteps } from '#lib/stores/jobs.svelte.ts';
import type { JobRunSummary } from '#lib/stores/jobRuns.svelte.ts';
import type { GitHubRequestRow, NewGitHubRequest } from '#lib/stores/githubRequests.ts';
import type { IssueThread, PullState, ThreadComment } from '#lib/github/requests.ts';

export const REPO = 'o/r';
export const CREATED = Date.now() - 60 * 60 * 1000;
export const CHECKOUT = '/home/me/r';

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
export class World {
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

	// For fixes.
	sandbox = false;
	remoteBranches: string[] = [];
	localBranches: string[] = [];
	files = new Map<string, string>();
	checks = { exit_code: 0 as number | null, stdout: 'ok', stderr: '', killed: false };
	failPush: string | null = null;
	subjects = ['fix: stop the crash on save'];
	jobs: Array<{ id: number; name: string; working_dir: string; type_config: string }> = [];
	jobRuns = new Map<number, JobRunSummary[]>();
	prState: PullState = 'open';
	failPr = false;
	nextPr = 50;

	/** Give the coding job one run in `status`. */
	jobRun(jobId: number, status: JobRunSummary['status'], error: string | null = null): void {
		const run = { id: 700 + jobId, job_id: jobId, status, error } as JobRunSummary;
		this.jobRuns.set(jobId, [run]);
	}

	openDraftPr(repo: string, pr: { head: string; base: string; title: string; body: string }) {
		this.calls.push(['open_pr', pr]);
		if (this.failPr) throw new Error('GitHub refused');
		const number = this.nextPr++;
		return { number, url: `https://github.com/${repo}/pull/${number}` };
	}

	createJob(input: { name: string; working_dir: string; type_config: string | null }) {
		const id = 300 + this.jobs.length;
		this.jobs.push({ id, ...input, type_config: input.type_config ?? '' });
		this.calls.push(['create_job', { id }]);
		return id;
	}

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

	/** The commands only a fix uses. */
	fixRoutes(): Record<string, InvokeRoute> {
		return {
			command_sandbox_probe: () => ({
				available: this.sandbox,
				reason: this.sandbox ? null : 'no namespaces'
			}),
			job_worktree_branch: (a) => {
				this.calls.push(['branch', a ?? {}]);
				return null;
			},
			job_worktree_push: (a) => {
				this.calls.push(['push', a ?? {}]);
				if (this.failPush) throw new Error(this.failPush);
				return { pushedCommit: 'def', commitSubjects: this.subjects };
			},
			fs_write_text: (a) => {
				this.files.set(`${String(a?.workdir)}/${String(a?.relPath)}`, String(a?.content));
				return null;
			},
			fs_read_text_full: (a) => {
				const text = this.files.get(`${String(a?.workdir)}/${String(a?.relPath)}`);
				if (text === undefined) throw new Error('not found');
				return text;
			},
			run_command_capture: (a) => {
				this.calls.push(['checks', a ?? {}]);
				return { ...this.checks, duration_ms: 1, out_of_memory: false, memory_limit_mb: null };
			},
			db_list_job_runs: (a) => this.jobRuns.get(a?.jobId as number) ?? [],
			db_github_requests_issue: (a) =>
				this.rows
					.filter((r) => r.repo === a?.repo && r.issueNumber === a?.issueNumber)
					.map((r) => ({ ...r })),
			db_github_requests_list: () => [...this.rows].reverse().map((r) => ({ ...r }))
		};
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
					remoteHaruspexBranches: this.remoteBranches,
					localHaruspexBranches: this.localBranches,
					warning: null
				};
			},
			...this.fixRoutes(),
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

export interface HarnessOpts {
	answer?: string | Error;
	/** The fix plan turn's answer. */
	plan?: string | Error;
	dailyLimit?: number | null;
}

export function harness(world: World, opts: HarnessOpts = {}) {
	const h = {
		chained: [] as number[],
		cancelled: [] as number[],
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
			const answer = o.turnKind === 'github_requests.plan_fix' ? opts.plan : opts.answer;
			if (answer instanceof Error) throw answer;
			const text = answer ?? 'It happens in `src/save.ts:42`.';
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
		startChainedRun: async (jobId: number) => {
			h.chained.push(jobId);
			return 800 + h.chained.length;
		},
		cancelRun: async (runId: number) => {
			h.cancelled.push(runId);
		},
		setResult: async (v: unknown) => {
			h.result = v as Record<string, unknown>;
		}
	} as unknown as JobRunContext;
	return { h, ctx };
}

/** An issue with one trigger from `author`. */
export function triggered(
	w: World,
	author = 'owner',
	body = '/haruspex investigate look at save',
	issue = 7
) {
	w.issue(issue);
	return w.comment(issue, author, body);
}
