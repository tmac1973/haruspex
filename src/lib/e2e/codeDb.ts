/**
 * The Code tab's commands for the UI end-to-end tests: an in-memory
 * `code_sessions` table, no background processes, and a project folder with
 * one file the scripted agent edits. See `installMocks.ts`.
 */

type Args = Record<string, unknown> | undefined;
type Handler = (args: Args) => unknown;

interface Row {
	id: string;
	title: string;
	root: string;
	wsl_distro: string | null;
	backend: string | null;
	reasoning_effort: string | null;
	thread: string;
	forked_from: string | null;
	forked_at: number | null;
	created_at: number;
	updated_at: number;
	read_only: boolean;
	worktree: string | null;
	notices_seen_at: number | null;
	agent_branch: string | null;
}

const rows = new Map<string, Row>();
/** Sessions the (one) window has open. */
const claimed = new Set<string>();
let seq = 0;
let turns = 0;

function row(id: unknown): Row {
	const r = rows.get(String(id));
	if (!r) throw new Error(`no code session ${String(id)}`);
	return r;
}

/**
 * The project's git state: a clean repo on `main`. A spec that wants changes
 * in it mocks `code_git_status`.
 */
const git = { branch: 'main', branches: ['feature', 'main'], changed: 0 };

/** Bound PRs by session id. */
const prs = new Map<string, ReturnType<typeof prRow>>();

function prRow(sessionId: string, number: number) {
	const url = `https://github.com/e2e/project/pull/${number}`;
	const check = (name: string, state: string) => ({
		name,
		state,
		required: true,
		run_id: 1,
		job_id: 2,
		url: `https://github.com/e2e/project/actions/runs/1/job/${name}`
	});
	return {
		session_id: sessionId,
		repo: 'e2e/project',
		number,
		url,
		head_branch: 'feature',
		via: 'gh',
		mcp_server_id: null,
		login: 'e2e',
		can_push: true,
		auto_fix: false,
		auto_merge: false,
		snapshot: {
			pr: { repo: 'e2e/project', number },
			node_id: 'PR_e2e',
			url,
			title: 'Fix date parsing',
			state: 'open',
			head_branch: 'feature',
			head_sha: 'abc1234',
			base_branch: 'main',
			mergeable: 'clean',
			checks: [check('frontend', 'success'), check('e2e-ui', 'failure')],
			comments: [],
			auto_merge_enabled: false,
			is_merge_queue: false,
			merge_queue_base: false,
			author: 'e2e',
			fetched_at: new Date(1_700_000_000_000).toISOString()
		},
		seen: {},
		pending: [],
		tries: {},
		quiet_since: null,
		next_poll_at: null,
		bound_at: new Date(1_700_000_000_000).toISOString()
	};
}

/** A clock that always moves forward, so list order is stable. */
let clock = 1_700_000_000_000;
const now = () => ++clock;

export const CODE_DB: Record<string, Handler> = {
	code_session_list: () =>
		[...rows.values()]
			.sort((a, b) => b.updated_at - a.updated_at)
			.map(({ id, title, root, wsl_distro, updated_at, forked_from, read_only, worktree }) => ({
				id,
				title,
				root,
				wsl_distro,
				updated_at,
				forked_from,
				read_only,
				worktree
			})),
	code_project_create: (a) => ({
		root: `${String(a?.parent)}/${String(a?.name).trim()}`,
		wslDistro: (a?.wslDistro as string | null) ?? null,
		notice: null
	}),
	code_session_create: (a) => {
		const t = now();
		const r: Row = {
			id: `code-${++seq}`,
			title: '',
			root: String(a?.root ?? ''),
			wsl_distro: (a?.wslDistro as string | null) ?? null,
			backend: (a?.backend as string | null) ?? null,
			reasoning_effort: (a?.effort as string | null) ?? null,
			thread: '',
			forked_from: null,
			forked_at: null,
			created_at: t,
			updated_at: t,
			read_only: false,
			worktree: a?.worktree ? `${String(a?.root ?? '')}-worktrees/session` : null,
			notices_seen_at: null,
			agent_branch: null
		};
		rows.set(r.id, r);
		return { ...r };
	},
	code_session_load: (a) => ({ ...row(a?.id) }),
	code_session_save: (a) => {
		const r = row(a?.id);
		if (typeof a?.base === 'number' && a.base !== r.updated_at) {
			return { saved: false, updated_at: r.updated_at };
		}
		r.thread = String(a?.thread ?? '');
		if (typeof a?.title === 'string') r.title = a.title;
		if (typeof a?.noticesSeenAt === 'number') r.notices_seen_at = a.noticesSeenAt;
		if (typeof a?.agentBranch === 'string') r.agent_branch = a.agentBranch;
		r.updated_at = Math.max(now(), r.updated_at + 1);
		return { saved: true, updated_at: r.updated_at };
	},
	code_session_set_root: (a) => {
		const r = row(a?.id);
		r.root = String(a?.root ?? '');
		r.wsl_distro = (a?.wslDistro as string | null) ?? null;
		return { ...r };
	},
	// Every folder is there; a spec that wants one gone mocks this.
	code_folder_exists: () => true,
	// The agent: a turn starts, takes every message sent meanwhile, and runs
	// until the page goes.
	code_send_turn: (a) => {
		const { sessionId } = (a as { req: { sessionId: string } }).req;
		return { sessionId, turnId: `code-turn-${++turns}` };
	},
	code_steer_turn: () => true,
	code_cancel_turn: () => true,
	code_turn_outcome: () => null,
	code_turn_live: () => null,
	code_subtask_notice_take: () => true,
	code_wsl_distros: () => [],
	code_powershell: () => null,
	// No scratch folder: the prompts then say nothing about one.
	agent_scratch_root: () => null,
	code_session_update_meta: (a) => {
		const r = row(a?.id);
		const patch = (a?.patch ?? {}) as Record<string, unknown>;
		if (typeof patch.title === 'string') r.title = patch.title;
		if ('backend' in patch) r.backend = (patch.backend as string | null) ?? null;
		if ('effort' in patch) r.reasoning_effort = (patch.effort as string | null) ?? null;
		return null;
	},
	code_session_delete: (a) => {
		rows.delete(String(a?.id));
		return null;
	},
	// Deleting a session discards its subtasks' worktrees: it has none here.
	code_subtask_worktrees_discard_session: () => null,
	code_session_fork: (a) => {
		const src = row(a?.id);
		const at = Number(a?.at ?? 0);
		const thread = JSON.parse(src.thread || '{"version":1,"messages":[]}');
		if (at > thread.messages.length) throw new Error('fork point past the end');
		const cut = (m: Record<string, unknown> | undefined) =>
			Object.fromEntries(Object.entries(m ?? {}).filter(([k]) => Number(k) < at));
		const t = now();
		const title = `${src.title} (fork)`.trim();
		// A worktree fork is rooted beside the project, on a branch named from its title.
		const branch = title
			.toLowerCase()
			.replace(/[^a-z0-9]+/g, '-')
			.replace(/^-|-$/g, '');
		const worktree = a?.mode === 'worktree' ? `/e2e/project-worktrees/${branch}` : null;
		if (worktree) git.branches = [...git.branches, branch].sort();
		const r: Row = {
			...src,
			id: `code-${++seq}`,
			title,
			root: worktree ?? src.root,
			read_only: a?.mode !== 'worktree',
			worktree,
			thread: JSON.stringify({
				...thread,
				messages: thread.messages.slice(0, at),
				messageSteps: cut(thread.messageSteps),
				messageStats: cut(thread.messageStats),
				messageStops: cut(thread.messageStops),
				messageHistorySent: cut(thread.messageHistorySent)
			}),
			forked_from: src.id,
			forked_at: at,
			notices_seen_at: null,
			agent_branch: null,
			created_at: t,
			updated_at: t
		};
		rows.set(r.id, r);
		return { ...r };
	},
	// One window in the browser: every claim is the main window's.
	code_session_claim: (a) => {
		claimed.add(String(a?.id));
		return { owner: null, handoff: null };
	},
	code_session_release: (a) => {
		claimed.delete(String(a?.id));
		return null;
	},
	code_session_open_ids: () => [...claimed],

	// One writer per folder, and nobody else writing in these tests.
	code_lease_take: () => null,
	code_lease_release: () => null,
	code_notice_record: () => null,
	code_notices_take: (a) => ({ notices: [], now: Number(a?.since ?? 0) }),

	// File checkpoints for Rewind to here: nothing is kept in these tests.
	code_checkpoint_before: () => null,
	code_checkpoint_after: () => null,
	code_checkpoint_plan: () => [],
	code_checkpoint_rewind: () => ({ restored: [], skipped: [] }),

	code_git_status: (a) => {
		const folder = String(a?.folder ?? '');
		const wt = folder.match(/^\/e2e\/project-worktrees\/([^/]+)/);
		if (!wt && !folder.startsWith('/e2e/project')) return null;
		return {
			repo_root: wt ? wt[0] : '/e2e/project',
			branch: wt ? wt[1] : git.branch,
			head: 'abc1234',
			changed: wt ? 0 : git.changed,
			untracked: 0,
			linked_worktree: !!wt,
			default_branch: 'main'
		};
	},
	code_git_branches: () => git.branches,

	// A session's PR (#1391): Link PR… binds any `e2e/project` PR, with one
	// failing check; anything else is another repository.
	code_pr_get: (a) => prs.get(String(a?.sessionId)) ?? null,
	code_pr_find: (a) => prs.get(String(a?.sessionId)) ?? null,
	code_pr_link: (a) => {
		const m = String(a?.url ?? '').match(/^https:\/\/github\.com\/e2e\/project\/pull\/(\d+)/);
		if (!m) throw new Error('That PR is in another repository.');
		const pr = prRow(String(a?.sessionId), Number(m[1]));
		prs.set(pr.session_id, pr);
		return pr;
	},
	code_pr_unlink: (a) => {
		prs.delete(String(a?.sessionId));
		return null;
	},
	code_pr_poll_now: () => null,
	code_pr_set_auto_merge: (a) => {
		const pr = prs.get(String(a?.sessionId));
		if (!pr) throw new Error('This session has no PR.');
		pr.auto_merge = Boolean(a?.enabled);
		pr.snapshot.auto_merge_enabled = pr.auto_merge;
		return pr;
	},
	code_pr_set_auto_fix: (a) => {
		const pr = prs.get(String(a?.sessionId));
		if (!pr) throw new Error('This session has no PR.');
		pr.auto_fix = Boolean(a?.enabled);
		return pr;
	},
	code_pr_take_fix: () => ({ kind: 'nothing' }),
	code_pr_fix_ended: () => null,
	code_git_switch: (a) => {
		if (git.changed > 0)
			throw new Error('error: Your local changes would be overwritten by checkout');
		git.branch = String(a?.branch);
		return null;
	},
	code_git_create_branch: (a) => {
		git.branch = String(a?.branch);
		git.branches = [...git.branches, git.branch].sort();
		return null;
	},
	code_git_worktree_remove: () => ({ kind: 'removed' }),

	code_bg_status: () => [],
	code_bg_stop_owner: () => 0,
	folder_open: () => null,
	'plugin:dialog|open': () => '/e2e/project',

	// The scripted agent's tools, in the project above. Nothing of the
	// app's own is protected from them here.
	app_protected_targets: () => ({ home: '/e2e', paths: [], ports: [] }),
	fs_edit_text: () => ({
		first_changed_line: 1,
		line_before: '# Helo',
		line_after: '# Hello',
		used_fuzzy: false
	}),
	// The record of the files the agent made (fs_delete, fs_move): none here.
	fs_created_status: () => 'foreign',
	fs_created_note: () => null,
	run_command_capture: () => ({
		stdout: '# Hello\n\nA project for the e2e tests.\n',
		stderr: '',
		exit_code: 0,
		duration_ms: 12,
		killed: false,
		out_of_memory: false,
		memory_limit_mb: null,
		stopped_background: false
	})
};
