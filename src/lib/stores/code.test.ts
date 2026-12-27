import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { ChatMessage } from '#lib/api.ts';
import type { SkillDoc } from '#lib/ipc/gen/SkillDoc.ts';

// The Tauri boundary is an in-memory `code_sessions` table, so a session can
// be saved, closed and loaded back by id as the app would.
const db = vi.hoisted(() => {
	const rows = new Map<string, Record<string, unknown>>();
	// The Rust claim map, as seen from the window these tests run in ('main').
	const owners = new Map<string, string>();
	const handoffs = new Map<string, string>();
	const alive = new Set<string>(['main']);
	// Phase 7b: who holds the folder, what others changed, and git per folder.
	const folders = {
		holder: null as string | null,
		notices: [] as unknown[],
		git: new Map<string, unknown>(),
		/** Folders that are gone. */
		missing: new Set<string>(),
		/** What `code_notices_take` gives as the next `since`. */
		now: 99
	};
	/** Commands that never answer, as a request the webview dropped. */
	const hung = new Set<string>();
	/** Sessions' PR rows, and what each `code_pr_take_fix` answers. */
	const prs = new Map<string, unknown>();
	const takes: unknown[] = [];
	/** Whether core takes steering (`code_steer_turn`): false once its turn has ended. */
	const steer = { taken: true };
	/** The subtasks core still runs, for `code_subtasks_live`. */
	const liveSubtasks = new Set<string>();
	let n = 0;
	const emptyThread = JSON.stringify({
		version: 1,
		savedAt: 0,
		messages: [],
		messageSteps: {},
		messageStats: {},
		messageStops: {},
		messageHistorySent: {}
	});
	return {
		rows,
		owners,
		handoffs,
		alive,
		folders,
		hung,
		prs,
		takes,
		steer,
		liveSubtasks,
		reset() {
			steer.taken = true;
			liveSubtasks.clear();
			hung.clear();
			prs.clear();
			takes.length = 0;
			folders.holder = null;
			folders.notices = [];
			folders.git.clear();
			folders.missing.clear();
			folders.now = 99;
			rows.clear();
			owners.clear();
			handoffs.clear();
			alive.clear();
			alive.add('main');
			n = 0;
		},
		handle(cmd: string, args: Record<string, unknown> = {}): unknown {
			if (hung.has(cmd)) return new Promise(() => {});
			switch (cmd) {
				case 'code_session_create': {
					n += 1;
					const row = {
						id: `s${n}`,
						title: '',
						root: args.root,
						wsl_distro: args.wslDistro ?? null,
						backend: args.backend ?? null,
						reasoning_effort: args.effort ?? null,
						thread: emptyThread,
						forked_from: null,
						forked_at: null,
						created_at: n,
						updated_at: n
					};
					rows.set(row.id, row);
					return { ...row };
				}
				case 'code_session_load': {
					const row = rows.get(args.id as string);
					if (!row) throw new Error('no such session');
					return { ...row };
				}
				case 'code_session_save': {
					const row = rows.get(args.id as string)!;
					const version = row.updated_at as number;
					if (args.base != null && args.base !== version) {
						return { saved: false, updated_at: version };
					}
					row.updated_at = version + 1;
					row.thread = args.thread;
					if (args.title != null) row.title = args.title;
					if (args.noticesSeenAt != null) row.notices_seen_at = args.noticesSeenAt;
					if (args.agentBranch != null) row.agent_branch = args.agentBranch;
					return { saved: true, updated_at: row.updated_at };
				}
				case 'code_session_update_meta': {
					const row = rows.get(args.id as string)!;
					const patch = args.patch as Record<string, unknown>;
					if ('title' in patch) row.title = patch.title;
					if ('backend' in patch) row.backend = patch.backend;
					if ('effort' in patch) row.reasoning_effort = patch.effort;
					if ('helpers' in patch) row.helpers = patch.helpers;
					if ('mcpServers' in patch) row.mcp_servers = patch.mcpServers;
					return undefined;
				}
				case 'code_bg_status':
					return [];
				case 'code_pr_get':
					return prs.get(args.sessionId as string) ?? null;
				case 'code_pr_take_fix':
					return takes.shift() ?? { kind: 'nothing' };
				case 'code_steer_turn':
					return steer.taken;
				case 'code_subtasks_live':
					return (args.subtaskIds as string[]).filter((id) => liveSubtasks.has(id));
				default:
					return this.windows(cmd, args);
			}
		},
		/** Fork, delete and the claim map: what phase 7 added. */
		windows(cmd: string, args: Record<string, unknown>): unknown {
			switch (cmd) {
				case 'code_session_fork': {
					const src = rows.get(args.id as string)!;
					const at = args.at as number;
					const thread = JSON.parse(src.thread as string);
					if (at > thread.messages.length) throw new Error('past the end');
					const cut = (m: Record<string, unknown>) =>
						Object.fromEntries(Object.entries(m ?? {}).filter(([k]) => Number(k) < at));
					n += 1;
					const row = {
						...src,
						id: `s${n}`,
						title: `${src.title} (fork)`.trim(),
						thread: JSON.stringify({
							...thread,
							messages: thread.messages.slice(0, at),
							messageSteps: cut(thread.messageSteps),
							messageStats: cut(thread.messageStats),
							messageStops: cut(thread.messageStops)
						}),
						forked_from: src.id,
						forked_at: at,
						root: args.mode === 'worktree' ? `/wt/s${n}` : src.root,
						read_only: args.mode !== 'worktree',
						worktree: args.mode === 'worktree' ? `/wt/s${n}` : null
					};
					rows.set(row.id, row);
					return { ...row };
				}
				case 'code_session_delete':
					rows.delete(args.id as string);
					return undefined;
				case 'code_checkpoint_plan':
					return [
						{ path: '/proj/a.ts', shown: 'a.ts', status: 'ready', reason: null, created: false }
					];
				case 'code_checkpoint_rewind':
					return { restored: args.restore ? ['a.ts'] : [], skipped: [] };
				case 'code_lease_take':
					return folders.holder;
				case 'code_notices_take': {
					const notices = folders.notices;
					folders.notices = [];
					return { notices, now: folders.now };
				}
				case 'code_git_status':
					return folders.git.get(args.folder as string) ?? null;
				case 'code_folder_exists':
					return !folders.missing.has(args.path as string);
				case 'code_session_set_root': {
					if (folders.missing.has(args.root as string)) throw new Error('No such folder');
					const row = rows.get(args.id as string)!;
					row.root = args.root;
					row.wsl_distro = args.wslDistro ?? null;
					return { ...row };
				}
				case 'code_git_worktree_remove':
					return { kind: 'removed' };
				case 'code_session_claim': {
					const id = args.id as string;
					const owner = owners.get(id);
					if (owner && owner !== 'main' && alive.has(owner)) return { owner, handoff: null };
					owners.set(id, 'main');
					const handoff = handoffs.get(id) ?? null;
					handoffs.delete(id);
					return { owner: null, handoff };
				}
				case 'code_session_release': {
					const id = args.id as string;
					const owner = owners.get(id);
					if (owner && owner !== 'main') return undefined;
					owners.delete(id);
					if (args.handoff) handoffs.set(id, args.handoff as string);
					return undefined;
				}
				default:
					return undefined;
			}
		}
	};
});

const mocks = vi.hoisted(() => ({
	chatCompletion: vi.fn(),
	withInferenceSlot: vi.fn(),
	watchHandlers: new Map<string, () => void>(),
	completedWatches: [] as { id: string }[],
	takeCodeWatches: vi.fn((owner: string): unknown[] => {
		void owner;
		return [];
	}),
	adoptCodeWatches: vi.fn(),
	raised: [] as string[],
	consumeWatches: vi.fn(),
	clearCodeWatches: vi.fn(),
	registerCodeBgWatch: vi.fn(),
	notify: vi.fn(async () => {})
}));

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore(
		{},
		(cmd: string, args?: Record<string, unknown>) => db.handle(cmd, args)
	)
);
vi.mock('@tauri-apps/api/webviewWindow', () => ({
	WebviewWindow: {
		getByLabel: async (label: string) => ({
			unminimize: async () => {},
			setFocus: async () => {
				mocks.raised.push(label);
			}
		})
	}
}));
vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);
vi.mock('#lib/notify.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/notify.ts')>()),
	notify: mocks.notify
}));
// Each turn is a scripted stand-in for the one core runs (`testing/coreCode.ts`).
vi.mock('#lib/stores/code/coreDriver.ts', async (importOriginal) =>
	(await import('#lib/testing/coreCode.ts')).mockCoreCodeDriver(importOriginal)
);
vi.mock('#lib/agent/inferenceQueue.svelte.ts', () => ({
	withInferenceSlot: mocks.withInferenceSlot
}));
vi.mock('#lib/agent/tools/index.ts', () => ({ getDisplayLabel: () => 'tool' }));
vi.mock('#lib/skills/project.ts', () => ({
	shellProject: async () => ({ root: null, agentsMd: null })
}));
vi.mock('#lib/inference/descriptor.ts', () => ({
	resolveBackendDescriptor: () => ({ contextSize: 8192, reasoningMode: { kind: 'none' } })
}));
// The summary call compaction makes.
vi.mock('#lib/api.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/api.ts')>()),
	chatCompletion: mocks.chatCompletion
}));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: {
			codeMaxIterations: 40,
			codeAutoApprove: false,
			codePrFixTries: 3,
			maxResponseTokensFileWrite: 8192,
			codeRunCommandTimeoutSecs: 30,
			imageModels: [],
			codeCustomSystemPrompt: ''
		}
	})
);
vi.mock('#lib/shell/backgroundWatch.ts', () => ({
	setCodeWatchCompletionHandler: (owner: string, fn: () => void) => {
		mocks.watchHandlers.set(owner, fn);
		return () => mocks.watchHandlers.delete(owner);
	},
	peekCompletedCodeWatches: () => mocks.completedWatches,
	buildWatchNotification: async () => 'A background command you started with watch has finished.',
	consumeWatches: (ids: string[]) => {
		mocks.consumeWatches(ids);
		mocks.completedWatches = mocks.completedWatches.filter((w) => !ids.includes(w.id));
	},
	clearCodeWatches: mocks.clearCodeWatches,
	registerCodeBgWatch: mocks.registerCodeBgWatch,
	takeCodeWatches: mocks.takeCodeWatches,
	adoptCodeWatches: (list: { id: string }[]) => {
		mocks.adoptCodeWatches(list);
		mocks.completedWatches.push(...list);
	}
}));
vi.mock('#lib/debugLog.ts', async (importOriginal) =>
	(await import('#lib/testing/debugLog.ts')).mockDebugLog(importOriginal)
);

import {
	closeSession,
	deleteSession,
	forkAndOpen,
	forkSession,
	getActiveSession,
	getOpenSessions,
	handOffSession,
	listenForPrPending,
	newSession,
	openSession,
	resetPrPendingListener,
	setActiveSession
} from '#lib/stores/code.svelte.ts';
import type { CodeSessionPr } from '#lib/ipc/gen/CodeSessionPr.ts';
import type { PrEvent } from '#lib/ipc/gen/PrEvent.ts';
import type { PrSnapshot } from '#lib/ipc/gen/PrSnapshot.ts';
import { invoke } from '@tauri-apps/api/core';
import { invokeCalls, invokeHandler } from '#lib/testing/invoke.ts';
import { decodeCodeSession } from '#lib/code/session.ts';
import { STOPPED_STEP_RESULT } from '#lib/code/commandResult.ts';
import { reportShellWait } from '#lib/code/shellBridge.ts';
import { openCodeAt } from '#lib/code/bridge.ts';
import { getActiveTab, setActiveTab } from '#lib/stores/activeTab.svelte.ts';
import {
	approveSession,
	codeApprovalKey,
	isSessionApproved
} from '#lib/stores/codeCommandApproval.svelte.ts';
import { runLiveCoreCodeTurn } from '#lib/stores/code/coreDriver.ts';
import { fireTauriEvent, resetTauriEvents } from '#lib/testing/event.ts';
import { noteSessionRenamed } from '#lib/stores/code/titleWatch.ts';
import { STOPPED_CALL_RESULT } from '#lib/stores/code/coreOutcome.ts';
import {
	answer,
	answers,
	call,
	compactsFirst,
	heldTurn,
	scripted,
	step,
	toolResult
} from '#lib/testing/coreCode.ts';

const turns = vi.mocked(runLiveCoreCodeTurn);

/** What each turn asked core to name the session from, in order. */
let namedFrom: (string | null)[] = [];

/** What the session had to tell the model with its last turn. */
function lastNotice(): string | null {
	return turns.mock.calls.at(-1)![2];
}

/** The arguments of the last `code_notices_take`. */
function lastTake() {
	return invokeCalls(vi.mocked(invoke), 'code_notices_take').at(-1);
}

function storedThread(id: string) {
	return decodeCodeSession(db.rows.get(id)!.thread as string);
}

beforeEach(async () => {
	for (const s of [...getOpenSessions()]) await closeSession(s.id);
	db.reset();
	vi.mocked(invoke).mockReset();
	namedFrom = [];
	const ok = answers('ok');
	turns.mockReset().mockImplementation((host, ...rest) => {
		namedFrom.push(host.nameFrom);
		return ok(host, ...rest);
	});
	mocks.withInferenceSlot
		.mockReset()
		.mockImplementation(async (o: { onAdmitted?: () => void }, fn: () => Promise<unknown>) => {
			o.onAdmitted?.();
			return fn();
		});
	mocks.completedWatches = [];
	mocks.consumeWatches.mockReset();
	mocks.clearCodeWatches.mockReset();
	mocks.registerCodeBgWatch.mockReset();
	mocks.takeCodeWatches.mockReset().mockReturnValue([]);
	mocks.adoptCodeWatches.mockReset();
	mocks.raised = [];
	mocks.notify.mockReset();
	resetTauriEvents();
	resetPrPendingListener();
});

describe('a Code session', () => {
	it('runs a turn, saves it, and loads back the same thread by id', async () => {
		const s = await newSession('/proj');
		turns.mockImplementationOnce(
			scripted((turn) => {
				turn.step({ ...step('c1', 'code_grep'), status: 'running' });
				turn.step(step('c1', 'code_grep', 'src/a.ts:1: x'));
				return answer('Found it.', {
					added: [call('c1', 'code_grep'), toolResult('c1', 'src/a.ts:1: x')]
				});
			})
		);
		await s.send('where is x defined?');

		expect(s.status).toBe('idle');
		expect(s.messages.map((m) => m.role)).toEqual(['user', 'assistant', 'tool', 'assistant']);
		expect(s.messageSteps[3]).toHaveLength(1);
		expect(storedThread(s.id)?.messages).toEqual(s.messages);

		await closeSession(s.id);
		const again = (await openSession(s.id))!;
		expect(again).not.toBe(s);
		expect(again.messages).toEqual(s.messages);
		expect(again.messageSteps).toEqual(s.messageSteps);
	});

	it('turns to stopped the saved cards of subtasks a quit left running', async () => {
		const s = await newSession('/proj');
		await closeSession(s.id);
		const card = (id: string, status: string, background: boolean) => ({
			id,
			toolName: 'delegate',
			query: id,
			status: 'running',
			subtask: {
				id,
				session: `code-${s.id}#subtask-${id}`,
				label: id,
				task: 'look',
				mode: 'read',
				status,
				steps: [],
				report: null,
				error: null,
				startedAt: 10,
				endedAt: null,
				background
			}
		});
		const row = db.rows.get(s.id)!;
		row.thread = JSON.stringify({
			version: 1,
			savedAt: 0,
			messages: [
				{ role: 'user', content: 'go' },
				{ role: 'assistant', content: 'started' }
			],
			messageSteps: {
				1: [
					card('gone', 'running', true),
					card('live', 'running', true),
					card('blk', 'queued', false)
				]
			},
			messageStats: {},
			messageStops: {},
			messageHistorySent: {}
		});
		row.updated_at = 500;
		db.liveSubtasks.add('live');

		const again = (await openSession(s.id))!;
		const statusOf = (id: string) =>
			again.messageSteps[1].find((st) => st.subtask?.id === id)?.subtask;
		await vi.waitFor(() => expect(statusOf('gone')?.status).toBe('stopped'));
		expect(statusOf('gone')?.endedAt).toBe(500);
		expect(statusOf('blk')?.status).toBe('stopped');
		expect(statusOf('live')?.status).toBe('running');
		await vi.waitFor(() =>
			expect(storedThread(s.id)?.messageSteps[1].map((st) => st.subtask?.status)).toEqual([
				'stopped',
				'running',
				'stopped'
			])
		);
	});

	it('opens a session with an empty thread as an empty session', async () => {
		const s = await newSession('/proj');
		await closeSession(s.id);
		const again = (await openSession(s.id))!;
		expect(again.messages).toEqual([]);
		expect(again.root).toBe('/proj');
	});

	it('focuses a session that is already open instead of loading it again', async () => {
		const s = await newSession('/proj');
		await newSession('/other');
		expect(await openSession(s.id)).toBe(s);
		expect(getActiveSession()).toBe(s);
		expect(getOpenSessions()).toHaveLength(2);
	});

	it('asks core to name it from its first message, once', async () => {
		const s = await newSession('/proj');
		await s.send('fix the build');
		expect(namedFrom).toEqual(['fix the build']);
		expect(s.nameFrom).toBeNull();
		await s.send('something else');
		expect(namedFrom).toEqual(['fix the build', null]);
	});

	it('asks core to name it from the skill when its first turn runs one', async () => {
		const skill = (name: string) =>
			({
				name,
				body: 'Do it.',
				dir: null,
				compatibility: null,
				files: [],
				filesTruncated: false,
				needs: [],
				buildsOn: null
			}) as SkillDoc;
		const s = await newSession('/proj');
		await s.send('/init', { skill: skill('init') });
		const t = await newSession('/proj');
		await t.send('/review the diff', { skill: skill('review') });
		expect(namedFrom).toEqual(['Run the init skill', 'Run the review skill: the diff']);
	});

	it('names nothing from slash commands that ran no skill', async () => {
		const s = await newSession('/proj');
		await s.send('/init');
		await s.send('  /review the diff');
		await s.send('now add a test');
		expect(namedFrom).toEqual([null, null, 'now add a test']);
	});

	it('asks for no name once the user gave it one', async () => {
		const s = await newSession('/proj');
		await s.rename('Lint fixes');
		await s.send('fix the lint');
		expect(namedFrom).toEqual([null]);
		expect(s.title).toBe('Lint fixes');
	});

	it('treats a saved title from a slash command as no title', async () => {
		const s = await newSession('/proj');
		db.rows.get(s.id)!.title = '/init';
		await closeSession(s.id);
		const again = (await openSession(s.id))!;
		expect(again.title).toBe('');
		await again.send('add a readme');
		expect(namedFrom).toEqual(['add a readme']);
	});

	it('shows the name core gave it, unless it has one by then', async () => {
		const s = await newSession('/proj');
		noteSessionRenamed(s.id, 'Fix the build');
		expect(s.title).toBe('Fix the build');
		expect(s.named).toBe(true);
		noteSessionRenamed(s.id, 'Something else');
		expect(s.title).toBe('Fix the build');
		noteSessionRenamed('not-open', 'Whatever');
	});

	it('keeps steering sent before core takes the turn, and gives it to core then', async () => {
		const s = await newSession('/proj');
		let admit = () => {};
		const admitted = new Promise<void>((r) => (admit = r));
		turns.mockImplementationOnce(
			scripted(
				async (t) => {
					await admitted;
					t.admit();
					await vi.waitFor(() =>
						expect(invokeCalls(vi.mocked(invoke), 'code_steer_turn')).toHaveLength(1)
					);
					return answer('done');
				},
				{ admitted: false }
			)
		);
		const sending = s.send('run the tests');
		await vi.waitFor(() => expect(turns).toHaveBeenCalledTimes(1));
		await s.send('only the unit ones');
		// Core has no turn yet: nothing goes to it, and nothing comes back.
		expect(invokeCalls(vi.mocked(invoke), 'code_steer_turn')).toEqual([]);
		expect(s.steering.map((m) => m.text)).toEqual(['only the unit ones']);
		admit();
		await sending;
		expect(invokeCalls(vi.mocked(invoke), 'code_steer_turn')).toEqual([
			{ sessionId: s.id, message: 'only the unit ones', images: null }
		]);
		expect(s.steering).toEqual([]);
		expect(s.returnedSteering).toEqual([]);
	});

	it('hands messages sent during a turn to core as steering', async () => {
		const s = await newSession('/proj');
		const turn = heldTurn();
		turns.mockImplementationOnce(turn.impl);
		const sending = s.send('run the tests');
		await turn.running;
		await s.send('only the unit ones');
		await s.send('', { images: ['data:image/png;base64,AAAA'] });
		await vi.waitFor(() =>
			expect(invokeCalls(vi.mocked(invoke), 'code_steer_turn')).toEqual([
				{ sessionId: s.id, message: 'only the unit ones', images: null },
				{ sessionId: s.id, message: '', images: ['data:image/png;base64,AAAA'] }
			])
		);
		expect(s.steering).toEqual([]);
		turn.finish();
		await sending;
		expect(turns).toHaveBeenCalledTimes(1);
		expect(s.returnedSteering).toEqual([]);
	});

	it('hands steering back to the input when core’s turn had already ended', async () => {
		const s = await newSession('/proj');
		const turn = heldTurn();
		turns.mockImplementationOnce(turn.impl);
		const sending = s.send('run the tests');
		await turn.running;
		db.steer.taken = false;
		await s.send('too late', { images: ['data:image/png;base64,AAAA'] });
		await vi.waitFor(() => expect(s.returnedSteering).toEqual(['too late']));
		expect(s.takeReturnedImages()).toEqual(['data:image/png;base64,AAAA']);
		turn.finish();
		await sending;
	});

	it('hands back steering the turn never delivered', async () => {
		const s = await newSession('/proj');
		const undeliveredSteering = [
			{ text: 'and lint' },
			{ text: 'like this', images: ['data:image/png;base64,AAAA'] }
		];
		const ends = answers('', { stopReason: 'max_iterations', undeliveredSteering });
		turns.mockImplementationOnce((...args) => {
			s.steeringSent = undeliveredSteering;
			return ends(...args);
		});
		await s.send('go');
		expect(s.takeReturnedSteering()).toEqual(['and lint', 'like this']);
		expect(s.returnedSteering).toEqual([]);
		expect(s.takeReturnedImages()).toEqual(['data:image/png;base64,AAAA']);
		expect(s.messageStops[1]).toBe('max_iterations');
	});

	it('saves the finished part of a stopped turn', async () => {
		const s = await newSession('/proj');
		const turn = heldTurn({ stoppedWith: [call('c1', 'x'), toolResult('c1', 'r')] });
		turns.mockImplementationOnce(turn.impl);
		const sending = s.send('refactor it');
		await turn.running;
		s.stop();
		await sending;
		expect(s.lastError).toBe('Stopped.');
		const saved = storedThread(s.id)!.messages;
		expect(saved.map((m) => m.role)).toEqual(['user', 'assistant', 'tool']);
	});

	it('goes idle when a call at the end of a turn never answers, and saves later', async () => {
		vi.useFakeTimers();
		try {
			const s = await newSession('/proj');
			db.hung.add('code_session_save');
			const sending = s.send('make a bear');
			await vi.advanceTimersByTimeAsync(10_000);
			await sending;
			expect(s.status).toBe('idle');
			expect(s.saveError).toBe('The session has not saved yet.');
			// The next save does not queue behind the one that never ended.
			db.hung.clear();
			await s.send('and a knight');
			expect(s.saveError).toBeNull();
			expect(storedThread(s.id)?.messages).toHaveLength(4);
		} finally {
			vi.useRealTimers();
		}
	});

	it('stops waiting for the end of a turn at once on Stop', async () => {
		const s = await newSession('/proj');
		db.hung.add('code_session_save');
		const sending = s.send('make a bear');
		await vi.waitFor(() => expect(s.messages).toHaveLength(2));
		s.stop();
		await sending;
		expect(s.status).toBe('idle');
		expect(s.saveError).toBe('The session has not saved yet.');
	});

	it('keeps the steps of a turn stopped mid-command, the running one marked stopped', async () => {
		const s = await newSession('/proj');
		const turn = heldTurn({
			before: (t) => {
				t.step({ ...step('c1', 'code_grep'), status: 'running' });
				t.step(step('c1', 'code_grep', 'src/a.ts:1: x'));
				t.step({ ...step('c2', 'run_command'), status: 'running' });
			},
			stoppedWith: [
				call('c1', 'code_grep'),
				toolResult('c1', 'src/a.ts:1: x'),
				call('c2', 'run_command', { command: 'sleep 60' }),
				toolResult('c2', STOPPED_CALL_RESULT)
			]
		});
		turns.mockImplementationOnce(turn.impl);
		const sending = s.send('wait a minute');
		await turn.running;
		expect(s.searchSteps).toHaveLength(2);
		s.stop();
		await sending;
		expect(s.lastError).toBe('Stopped.');
		const saved = storedThread(s.id)!;
		expect(saved.messages.map((m) => m.role)).toEqual([
			'user',
			'assistant',
			'tool',
			'assistant',
			'tool'
		]);
		const steps = saved.messageSteps[4];
		expect(steps.map((st) => [st.toolName, st.status])).toEqual([
			['code_grep', 'done'],
			['run_command', 'done']
		]);
		expect(steps[0].result).toBe('src/a.ts:1: x');
		expect(steps[1].result).toBe(STOPPED_STEP_RESULT);
	});

	it('shows waiting-shell while open_in_shell waits, then runs on', async () => {
		const s = await newSession('/proj');
		const turn = heldTurn();
		turns.mockImplementationOnce(turn.impl);
		const sending = s.send('install it');
		await turn.running;
		expect(s.status).toBe('running');
		const focus = vi.fn();
		const cancel = vi.fn();
		reportShellWait(s.id, { shellName: 'Shell 2', command: 'sudo make install', focus, cancel });
		expect(s.status).toBe('waiting-shell');
		expect(s.busy).toBe(true);
		expect(s.shellWait?.shellName).toBe('Shell 2');
		s.goToShell();
		s.cancelShellWait();
		expect(focus).toHaveBeenCalledOnce();
		expect(cancel).toHaveBeenCalledOnce();
		reportShellWait(s.id, null);
		expect(s.status).toBe('running');
		expect(s.shellWait).toBeNull();
		turn.finish();
		await sending;
		expect(s.status).toBe('idle');
	});

	it('ignores another session’s shell wait', async () => {
		const a = await newSession('/proj');
		const b = await newSession('/proj');
		const turn = heldTurn();
		turns.mockImplementationOnce(turn.impl);
		const sending = a.send('go');
		await turn.running;
		reportShellWait(b.id, {
			shellName: 'Shell 1',
			command: 'x',
			focus: () => {},
			cancel: () => {}
		});
		expect(a.status).toBe('running');
		expect(b.status).toBe('idle');
		turn.finish();
		await sending;
	});

	it('runs its turns on its own backend and effort, and saves changes to them', async () => {
		const s = await newSession('/proj');
		const backend = { baseUrl: 'http://remote', modelId: 'm' };
		await s.setBackend(backend);
		await s.setEffort('low');
		expect(db.rows.get(s.id)!.backend).toBe(JSON.stringify(backend));
		expect(db.rows.get(s.id)!.reasoning_effort).toBe('low');
		let seen: unknown = null;
		turns.mockImplementationOnce(
			scripted((t) => {
				seen = { id: t.host.id, backend: t.host.backend, effort: t.host.effort };
			})
		);
		await s.send('hi');
		expect(seen).toEqual({ id: s.id, backend, effort: 'low' });
		await s.setBackend(null);
		expect(db.rows.get(s.id)!.backend).toBeNull();
	});

	it('runs its turns with its own helpers, and saves changes to them', async () => {
		const s = await newSession('/proj');
		await s.setSessionHelpers(['three']);
		expect(db.rows.get(s.id)!.helpers).toBe('["three"]');
		let seen: string[] | null = null;
		turns.mockImplementationOnce(scripted((t) => void (seen = t.host.helpers)));
		await s.send('hi');
		expect(seen).toEqual(['three']);
		await s.setSessionHelpers(null);
		expect(db.rows.get(s.id)!.helpers).toBeNull();
	});

	it('runs its turns with its own MCP servers, saves changes, and rolls back on failure', async () => {
		const s = await newSession('/proj');
		await s.setSessionMcpServers(['mcp-godot']);
		expect(s.mcpServers).toEqual(['mcp-godot']);
		expect(db.rows.get(s.id)!.mcp_servers).toBe('["mcp-godot"]');
		let seen: string[] | null = null;
		turns.mockImplementationOnce(scripted((t) => void (seen = t.host.mcpServers)));
		await s.send('hi');
		expect(seen).toEqual(['mcp-godot']);
		await s.setSessionMcpServers(null);
		expect(s.mcpServers).toBeNull();
		expect(db.rows.get(s.id)!.mcp_servers).toBeNull();

		vi.mocked(invoke).mockRejectedValueOnce(new Error('db write failed'));
		await expect(s.setSessionMcpServers(['mcp-1'])).rejects.toThrow('db write failed');
		expect(s.mcpServers).toBeNull();
	});

	it('saves a turn as it goes, so an app closed mid-turn keeps it', async () => {
		const s = await newSession('/proj');
		const grep = [call('c1', 'code_grep'), toolResult('c1', 'src/a.ts:1: x')];
		const turn = heldTurn({
			before: (t) => {
				t.step({ ...step('c1', 'code_grep'), status: 'running' });
				t.step(step('c1', 'code_grep', 'src/a.ts:1: x'));
				// What core's step sync saves: whole call/result pairs only.
				t.hooks.onCheckpoint(grep);
			}
		});
		turns.mockImplementationOnce(turn.impl);
		const sending = s.send('where is x?');
		await turn.running;
		await vi.waitFor(() =>
			expect(storedThread(s.id)?.messages.map((m) => m.role)).toEqual(['user', 'assistant', 'tool'])
		);
		const steps = storedThread(s.id)!.messageSteps[2];
		expect(steps.map((st) => [st.toolName, st.status])).toEqual([['code_grep', 'done']]);

		// What a restart now would load: the turn so far, ready to go on from.
		const reopened = decodeCodeSession(db.rows.get(s.id)!.thread as string)!;
		expect(reopened.messages[2].content).toBe('src/a.ts:1: x');

		turn.finish('Found it.', { added: grep });
		await sending;
		expect(storedThread(s.id)!.messages.map((m) => m.role)).toEqual([
			'user',
			'assistant',
			'tool',
			'assistant'
		]);
	});

	it('saves the opening message once core takes the turn, before the model answers', async () => {
		const s = await newSession('/proj');
		const turn = heldTurn();
		turns.mockImplementationOnce(turn.impl);
		const sending = s.send('start on it');
		await turn.running;
		await vi.waitFor(() => expect(storedThread(s.id)?.messages).toHaveLength(1));
		expect(storedThread(s.id)!.messages[0].content).toBe('start on it');
		turn.finish();
		await sending;
		expect(storedThread(s.id)!.messages).toHaveLength(2);
	});

	it('counts tokens across turns and keeps the count', async () => {
		const s = await newSession('/proj');
		const usage = (p: number, c: number) => ({
			prompt_tokens: p,
			completion_tokens: c,
			total_tokens: p + c
		});
		turns.mockImplementation(
			scripted((t) => {
				t.hooks.onUsage(usage(1000, 50), 8192);
				t.hooks.onUsage(usage(1200, 80), 8192);
				return answer('ok');
			})
		);
		await s.send('one');
		await s.send('two');
		expect(s.totals).toMatchObject({ promptTokens: 4400, completionTokens: 260, calls: 4 });
		expect(s.totals.subagentCalls).toBe(0);
		// A local model: no cost.
		expect(s.totals.costUsd).toBeNull();
		await closeSession(s.id);
		const again = (await openSession(s.id))!;
		expect(again.totals).toEqual(s.totals);
	});

	it('renames', async () => {
		const s = await newSession('/proj');
		await s.rename('  Lint fixes ');
		expect(s.title).toBe('Lint fixes');
		expect(db.rows.get(s.id)!.title).toBe('Lint fixes');
	});
});

describe('background watch completions', () => {
	it('start a turn when the session is idle', async () => {
		const s = await newSession('/proj');
		mocks.completedWatches = [{ id: 'watch-1' }];
		mocks.watchHandlers.get(s.id)!();
		await vi.waitFor(() => expect(turns).toHaveBeenCalledTimes(1));
		await vi.waitFor(() => expect(s.status).toBe('idle'));
		expect(mocks.consumeWatches).toHaveBeenCalledWith(['watch-1']);
		expect(String(s.messages[0].content)).toContain('has finished');
	});

	it('wait for a running turn to end', async () => {
		const s = await newSession('/proj');
		const turn = heldTurn();
		turns.mockImplementationOnce(turn.impl);
		const sending = s.send('build it');
		await turn.running;
		mocks.completedWatches = [{ id: 'watch-1' }];
		mocks.watchHandlers.get(s.id)!();
		await Promise.resolve();
		expect(mocks.consumeWatches).not.toHaveBeenCalled();
		turn.finish();
		await sending;
		await vi.waitFor(() => expect(turns).toHaveBeenCalledTimes(2));
		await vi.waitFor(() => expect(s.status).toBe('idle'));
		expect(s.messages.filter((m) => m.role === 'user')).toHaveLength(2);
	});

	it('wait after a turn that stopped at the limit, until the user carries on', async () => {
		const s = await newSession('/proj');
		turns.mockImplementationOnce(answers('', { stopReason: 'max_iterations' }));
		await s.send('go');
		mocks.completedWatches = [{ id: 'watch-1' }];
		mocks.watchHandlers.get(s.id)!();
		await new Promise((r) => setTimeout(r, 0));
		expect(turns).toHaveBeenCalledTimes(1);
		expect(mocks.consumeWatches).not.toHaveBeenCalled();

		await s.continueTurn();
		await vi.waitFor(() => expect(turns).toHaveBeenCalledTimes(3));
		await vi.waitFor(() => expect(s.status).toBe('idle'));
		expect(mocks.consumeWatches).toHaveBeenCalledWith(['watch-1']);
	});

	it('wait after the user stops a turn', async () => {
		const s = await newSession('/proj');
		const turn = heldTurn();
		turns.mockImplementationOnce(turn.impl);
		const sending = s.send('build it');
		await turn.running;
		s.stop();
		await sending;
		mocks.completedWatches = [{ id: 'watch-1' }];
		mocks.watchHandlers.get(s.id)!();
		await new Promise((r) => setTimeout(r, 0));
		expect(turns).toHaveBeenCalledTimes(1);
	});

	it('do nothing when none has finished', async () => {
		const s = await newSession('/proj');
		mocks.watchHandlers.get(s.id)!();
		await Promise.resolve();
		expect(turns).not.toHaveBeenCalled();
	});
});

describe('Auto-fix', () => {
	const snapshot: PrSnapshot = {
		pr: { repo: 'o/n', number: 7 },
		node_id: 'PR_x',
		url: 'https://github.com/o/n/pull/7',
		title: 'Fix parsing',
		state: 'open',
		head_branch: 'fix',
		head_sha: 'abc',
		base_branch: 'main',
		mergeable: 'clean',
		checks: [],
		comments: [],
		auto_merge_enabled: false,
		is_merge_queue: false,
		merge_queue_base: false,
		author: 'me',
		fetched_at: '2026-11-28T12:00:00Z'
	};
	const failed: PrEvent = {
		kind: 'checks_failed',
		head_sha: 'abc',
		checks: [{ name: 'ci', state: 'failure', required: true, run_id: 1, job_id: 2, url: null }]
	};
	const comments: PrEvent = {
		kind: 'comments',
		comments: [
			{
				id: 'c1',
				author: 'reviewer',
				is_bot: false,
				body: 'Rename it',
				url: 'https://github.com/o/n/pull/7#c1',
				created_at: '2026-11-28T12:00:00Z',
				kind: 'conversation'
			}
		]
	};
	/** What Rust answers when Auto-fix has a turn to run. */
	const fixRun = {
		kind: 'run',
		message: '[Auto-fix] PR #7 needs attention:\n\nFailed checks:\n- ci'
	};

	/** Bind a PR with Auto-fix on and `pending` held to session `id`. */
	function bindPr(id: string, pending: PrEvent[]): void {
		const row: CodeSessionPr = {
			session_id: id,
			repo: 'o/n',
			number: 7,
			url: snapshot.url,
			head_branch: 'fix',
			via: 'gh',
			mcp_server_id: null,
			login: 'me',
			can_push: true,
			auto_fix: true,
			auto_merge: false,
			snapshot,
			seen: {},
			pending,
			tries: {},
			quiet_since: null,
			next_poll_at: null,
			bound_at: '2026-11-28T12:00:00Z'
		};
		db.prs.set(id, row);
	}

	function pending(sessionId: string): void {
		expect(fireTauriEvent('code-pr-pending', { sessionId })).toBeGreaterThan(0);
	}

	it('waits for a running turn, then starts one turn with everything held', async () => {
		const s = await newSession('/proj');
		const turn = heldTurn();
		turns.mockImplementationOnce(turn.impl);
		const sending = s.send('build it');
		await turn.running;
		bindPr(s.id, [failed, comments]);
		db.takes.push({
			kind: 'run',
			message: '[Auto-fix] PR #7 needs attention:\n\nFailed checks:\n- ci\n\n> Rename it'
		});
		pending(s.id);
		await new Promise((r) => setTimeout(r, 0));
		expect(invokeCalls(vi.mocked(invoke), 'code_pr_take_fix')).toHaveLength(0);

		turn.finish();
		await sending;
		await vi.waitFor(() => expect(turns).toHaveBeenCalledTimes(2));
		await vi.waitFor(() => expect(s.status).toBe('idle'));
		expect(invokeCalls(vi.mocked(invoke), 'code_pr_take_fix')[0]).toEqual({
			sessionId: s.id,
			maxTries: 3
		});
		// The next take finds nothing: still the one Auto-fix turn.
		await new Promise((r) => setTimeout(r, 0));
		expect(turns).toHaveBeenCalledTimes(2);
		const opening = String(s.messages.filter((m) => m.role === 'user')[1].content);
		expect(opening).toMatch(/^\[Auto-fix\] PR #7 needs attention:/);
		expect(opening).toContain('- ci');
		expect(opening).toContain('> Rename it');
		expect(mocks.notify).not.toHaveBeenCalled();
	});

	it('starts no turn when it gives up, and says so', async () => {
		const s = await newSession('/proj');
		bindPr(s.id, [failed]);
		await s.pr.load();
		db.takes.push({ kind: 'gave_up', note: 'Auto-fix gave up on ci after 3 tries.' });
		pending(s.id);
		await vi.waitFor(() => expect(mocks.notify).toHaveBeenCalled());
		expect(mocks.notify).toHaveBeenCalledWith(
			'#7 Fix parsing',
			'Auto-fix gave up on ci after 3 tries.'
		);
		expect(turns).not.toHaveBeenCalled();
	});

	it('waits after a stopped turn until the user carries on', async () => {
		const s = await newSession('/proj');
		turns.mockImplementationOnce(answers('', { stopReason: 'max_iterations' }));
		await s.send('go');
		bindPr(s.id, [failed]);
		db.takes.push(fixRun);
		pending(s.id);
		await new Promise((r) => setTimeout(r, 0));
		expect(invokeCalls(vi.mocked(invoke), 'code_pr_take_fix')).toHaveLength(0);

		await s.send('carry on');
		await vi.waitFor(() => expect(turns).toHaveBeenCalledTimes(3));
		await vi.waitFor(() => expect(s.status).toBe('idle'));
	});

	it('tells the user once when its turn waits for an approval', async () => {
		const s = await newSession('/proj');
		bindPr(s.id, [failed]);
		db.takes.push(fixRun);
		turns.mockImplementationOnce(
			scripted(async (t) => {
				t.hooks.onApprovalWait?.(true);
				t.hooks.onApprovalWait?.(false);
				t.hooks.onApprovalWait?.(true);
				return answer('Fixed.');
			})
		);
		pending(s.id);
		await vi.waitFor(() => expect(turns).toHaveBeenCalledTimes(1));
		await vi.waitFor(() => expect(s.status).toBe('idle'));
		expect(mocks.notify).toHaveBeenCalledTimes(1);
		expect(mocks.notify).toHaveBeenCalledWith(
			'#7 Fix parsing',
			'Auto-fix is waiting for your approval.'
		);
	});

	it('says nothing when a turn the user sent waits for an approval', async () => {
		const s = await newSession('/proj');
		bindPr(s.id, []);
		turns.mockImplementationOnce(
			scripted(async (t) => {
				t.hooks.onApprovalWait?.(true);
				return answer('Done.');
			})
		);
		await s.send('run it');
		expect(mocks.notify).not.toHaveBeenCalled();
	});

	it('opens a session in the background without changing the shown one', async () => {
		const shown = await newSession('/proj');
		const closed = await newSession('/other');
		await closeSession(closed.id);
		setActiveSession(shown.id);
		await openSession(closed.id, { background: true });
		expect(getOpenSessions().map((s) => s.id)).toContain(closed.id);
		expect(getActiveSession()?.id).toBe(shown.id);
		await openSession(closed.id);
		expect(getActiveSession()?.id).toBe(closed.id);
	});

	it('only the main window opens a session that is open nowhere', async () => {
		const shown = await newSession('/proj');
		const closed = await newSession('/other');
		await closeSession(closed.id);
		bindPr(closed.id, [failed]);
		db.takes.push(fixRun);
		pending(closed.id);
		await new Promise((r) => setTimeout(r, 0));
		expect(getOpenSessions().map((s) => s.id)).not.toContain(closed.id);

		listenForPrPending({ opensClosed: true });
		pending(closed.id);
		await vi.waitFor(() => expect(turns).toHaveBeenCalledTimes(1));
		const opened = getOpenSessions().find((s) => s.id === closed.id)!;
		await vi.waitFor(() => expect(opened.status).toBe('idle'));
		expect(getActiveSession()?.id).toBe(shown.id);
		expect(String(opened.messages[0].content)).toContain('[Auto-fix]');
	});
});

describe('a watched background command a core turn started', () => {
	it('is followed by the window that holds its session, and no other', async () => {
		const s = await newSession('/proj');
		const event = {
			owner: s.id,
			processId: 'bg-1',
			command: 'cargo build',
			logPath: '/logs/bg-1.log',
			startedAtMs: 1
		};
		expect(fireTauriEvent('code://bg-watch', event)).toBeGreaterThan(0);
		fireTauriEvent('code://bg-watch', { ...event, owner: 'held-elsewhere' });
		expect(mocks.registerCodeBgWatch).toHaveBeenCalledTimes(1);
		expect(mocks.registerCodeBgWatch).toHaveBeenCalledWith(event);
	});
});

describe('closing a session', () => {
	it('stops its background processes and forgets its approval', async () => {
		const s = await newSession('/proj');
		approveSession(codeApprovalKey(s.id));
		await closeSession(s.id);
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('code_bg_stop_owner', { owner: s.id });
		expect(mocks.clearCodeWatches).toHaveBeenCalledWith(s.id);
		expect(isSessionApproved(codeApprovalKey(s.id))).toBe(false);
		expect(mocks.watchHandlers.has(s.id)).toBe(false);
		expect(getOpenSessions()).toEqual([]);
		expect(getActiveSession()).toBeNull();
	});

	it('saves a turn it stops', async () => {
		const s = await newSession('/proj');
		const turn = heldTurn();
		turns.mockImplementationOnce(turn.impl);
		void s.send('long job');
		await turn.running;
		await closeSession(s.id);
		expect(storedThread(s.id)?.messages).toEqual([{ role: 'user', content: 'long job' }]);
	});
});

describe('one window per session', () => {
	it('claims a session it opens and releases it on close', async () => {
		const s = await newSession('/proj');
		expect(db.owners.get(s.id)).toBe('main');
		await closeSession(s.id);
		expect(db.owners.has(s.id)).toBe(false);
		await openSession(s.id);
		expect(db.owners.get(s.id)).toBe('main');
	});

	it('brings forward the window that has a session instead of opening it', async () => {
		const s = await newSession('/proj');
		await closeSession(s.id);
		db.owners.set(s.id, `code-${s.id}`);
		db.alive.add(`code-${s.id}`);
		expect(await openSession(s.id)).toBeNull();
		expect(getOpenSessions()).toHaveLength(0);
		expect(mocks.raised).toEqual([`code-${s.id}`]);
	});

	it('treats a claim whose window is gone as free', async () => {
		const s = await newSession('/proj');
		await closeSession(s.id);
		db.owners.set(s.id, `code-${s.id}`); // never alive: the window closed
		const again = await openSession(s.id);
		expect(again?.id).toBe(s.id);
		expect(db.owners.get(s.id)).toBe('main');
		expect(mocks.raised).toEqual([]);
	});

	it('hands a session off without stopping its background processes', async () => {
		const s = await newSession('/proj');
		const watch = {
			id: 'watch-1',
			source: 'code_bg',
			owner: s.id,
			processId: 'bg-1',
			command: 'npm run dev',
			logPath: '/l',
			startedAtMs: 0
		};
		mocks.takeCodeWatches.mockReturnValueOnce([watch]);
		expect(await handOffSession(s.id)).toBe(true);
		expect(getOpenSessions()).toHaveLength(0);
		expect(vi.mocked(invoke)).not.toHaveBeenCalledWith('code_bg_stop_owner', expect.anything());
		expect(db.owners.has(s.id)).toBe(false);
		expect(JSON.parse(db.handoffs.get(s.id)!)).toEqual({ draft: null, watches: [watch] });

		// Whichever window opens it next takes the watches, and the
		// completion handler is that window's.
		mocks.watchHandlers.clear();
		const again = await openSession(s.id);
		expect(mocks.adoptCodeWatches).toHaveBeenCalledWith([watch]);
		expect(db.handoffs.has(s.id)).toBe(false);
		expect(mocks.watchHandlers.has(again!.id)).toBe(true);
	});

	it('carries "allow for this session" to the window that opens it next', async () => {
		const s = await newSession('/proj');
		approveSession(codeApprovalKey(s.id));
		expect(await handOffSession(s.id)).toBe(true);
		expect(JSON.parse(db.handoffs.get(s.id)!)).toEqual({
			watches: [],
			draft: null,
			approved: true
		});
		// Gone from the window it left.
		expect(isSessionApproved(codeApprovalKey(s.id))).toBe(false);
		await openSession(s.id);
		expect(isSessionApproved(codeApprovalKey(s.id))).toBe(true);

		// Closing the tab, unlike moving it, ends the approval.
		await closeSession(s.id);
		await openSession(s.id);
		expect(isSessionApproved(codeApprovalKey(s.id))).toBe(false);
	});

	it('hands off no approval the user never gave', async () => {
		const s = await newSession('/proj');
		await handOffSession(s.id);
		expect(JSON.parse(db.handoffs.get(s.id)!)).toEqual({ watches: [], draft: null });
		await openSession(s.id);
		expect(isSessionApproved(codeApprovalKey(s.id))).toBe(false);
	});

	it('delivers a watch that finished during the move once the session is open again', async () => {
		const s = await newSession('/proj');
		const done = {
			id: 'watch-2',
			source: 'code_bg',
			owner: s.id,
			processId: 'bg-2',
			command: 'make',
			logPath: '/l',
			startedAtMs: 0,
			exitCode: 0
		};
		mocks.takeCodeWatches.mockReturnValueOnce([done]);
		await handOffSession(s.id);
		const again = (await openSession(s.id))!;
		await vi.waitFor(() => expect(turns).toHaveBeenCalledTimes(1));
		await vi.waitFor(() => expect(again.status).toBe('idle'));
		expect(again.messages[0]).toEqual({
			role: 'user',
			content: 'A background command you started with watch has finished.'
		});
	});

	it('will not hand off a session while a turn runs', async () => {
		const s = await newSession('/proj');
		const turn = heldTurn();
		turns.mockImplementationOnce(turn.impl);
		const sending = s.send('go');
		await turn.running;
		expect(await handOffSession(s.id)).toBe(false);
		expect(getOpenSessions()).toContain(s);
		expect(db.owners.get(s.id)).toBe('main');
		turn.finish();
		await sending;
	});

	it('refuses to delete a session another window has open', async () => {
		const s = await newSession('/proj');
		await closeSession(s.id);
		db.owners.set(s.id, `code-${s.id}`);
		db.alive.add(`code-${s.id}`);
		expect(await deleteSession(s.id)).toBe(false);
		expect(db.rows.has(s.id)).toBe(true);
		db.alive.delete(`code-${s.id}`);
		expect(await deleteSession(s.id)).toEqual({ worktree: null });
		expect(db.rows.has(s.id)).toBe(false);
		expect(db.owners.has(s.id)).toBe(false);
	});

	it('removes the copies its subtasks kept when the session is deleted', async () => {
		const s = await newSession('/proj');
		await deleteSession(s.id);
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('code_subtask_worktrees_discard_session', {
			folder: '/proj',
			sessionId: s.id,
			wslDistro: null
		});
	});
});

/** A session with two answered turns: user, assistant, user, assistant. */
async function twoTurns() {
	const s = await newSession('/proj');
	turns.mockImplementationOnce(answers('first answer'));
	await s.send('first question');
	turns.mockImplementationOnce(answers('second answer'));
	await s.send('second question');
	return s;
}

describe('fork from a message', () => {
	it('keeps everything up to and including a forked answer', async () => {
		const s = await twoTurns();
		const fork = (await forkAndOpen(s.id, 1))!;
		expect(fork.id).not.toBe(s.id);
		expect(fork.messages.map((m) => m.content)).toEqual(['first question', 'first answer']);
		expect(fork.prefill).toEqual({ text: '', images: [] });
		expect(getActiveSession()).toBe(fork);
		expect(db.rows.get(fork.id)!.forked_from).toBe(s.id);
		// The source is untouched.
		expect(s.messages).toHaveLength(4);
	});

	it('keeps what came before a forked user message, and hands its text to the input', async () => {
		const s = await twoTurns();
		const fork = (await forkAndOpen(s.id, 2))!;
		expect(fork.messages.map((m) => m.content)).toEqual(['first question', 'first answer']);
		expect(fork.takePrefill()).toEqual({ text: 'second question', images: [] });
		expect(fork.prefill).toBeNull();
	});

	it('forks the first and the last message', async () => {
		const s = await twoTurns();
		const first = (await forkAndOpen(s.id, 0))!;
		expect(first.messages).toEqual([]);
		expect(first.prefill?.text).toBe('first question');
		const last = (await forkAndOpen(s.id, 3))!;
		expect(last.messages).toHaveLength(4);
	});

	it('does not copy background processes or watches', async () => {
		const s = await twoTurns();
		const fork = (await forkAndOpen(s.id, 1))!;
		expect(mocks.takeCodeWatches).not.toHaveBeenCalled();
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('code_bg_status', { owner: fork.id });
		expect(vi.mocked(invoke)).not.toHaveBeenCalledWith('code_bg_start', expect.anything());
	});

	it('will not fork while a turn runs, or from a tool message', async () => {
		const s = await twoTurns();
		const turn = heldTurn();
		turns.mockImplementationOnce(turn.impl);
		const sending = s.send('third');
		await turn.running;
		await expect(forkSession(s.id, 1)).rejects.toThrow(/turn/);
		turn.finish();
		await sending;
		s.messages = [...s.messages, { role: 'tool', tool_call_id: 'x', content: 'r' }];
		await expect(forkSession(s.id, s.messages.length - 1)).rejects.toThrow();
	});
});

describe('rewind to here', () => {
	const saved = (id: string) => JSON.parse(db.rows.get(id)!.thread as string);

	it('cuts the thread back to an answer in place, putting the files back', async () => {
		const s = await twoTurns();
		s.messageStats = { 1: { tokensPerSecond: 1 }, 3: { tokensPerSecond: 2 } } as never;
		expect(await s.planRewind(1)).toEqual({
			at: 2,
			files: [expect.objectContaining({ shown: 'a.ts' })]
		});
		const report = await s.rewind(1, { restoreFiles: true });
		expect(report).toEqual({ restored: ['a.ts'], skipped: [], prefill: null });
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('code_checkpoint_rewind', {
			sessionId: s.id,
			at: 2,
			workdir: '/proj',
			restore: true,
			overwrite: []
		});
		expect(s.messages.map((m) => m.content)).toEqual(['first question', 'first answer']);
		expect(Object.keys(s.messageStats)).toEqual(['1']);
		expect(saved(s.id).messages).toHaveLength(2);
		expect(getOpenSessions()).toHaveLength(1);
	});

	it('rewinds to one of your messages and hands it back to the input', async () => {
		const s = await twoTurns();
		const report = await s.rewind(2, { restoreFiles: false, overwrite: ['/proj/b.ts'] });
		expect(report.restored).toEqual([]);
		expect(vi.mocked(invoke)).toHaveBeenCalledWith(
			'code_checkpoint_rewind',
			expect.objectContaining({ at: 2, restore: false, overwrite: ['/proj/b.ts'] })
		);
		expect(s.messages).toHaveLength(2);
		expect(s.takePrefill()).toEqual({ text: 'second question', images: [] });
	});

	it('sends what was said aloud meanwhile, on the thread as it is after', async () => {
		const s = await twoTurns();
		const real = vi.mocked(invoke).getMockImplementation()!;
		vi.mocked(invoke).mockImplementation(async (cmd, args, options) => {
			if (cmd === 'code_checkpoint_rewind') expect(await s.say('try it with a map')).toBe(true);
			return real(cmd, args, options);
		});
		await s.rewind(1, { restoreFiles: true });
		vi.mocked(invoke).mockImplementation(real);
		await vi.waitFor(() => expect(s.messages).toHaveLength(4));
		expect(s.messages[2]).toEqual({ role: 'user', content: 'try it with a map' });
		await vi.waitFor(() => expect(s.busy).toBe(false));
	});

	it("saves each turn's files under where the turn began", async () => {
		const s = await newSession('/proj');
		await s.send('first');
		turns.mockImplementationOnce(
			scripted(async (t) => {
				const guard = t.host.turnGuard!;
				await guard.beforeWrite!(['a.ts']);
				await guard.afterWrite!(['a.ts']);
			})
		);
		await s.send('second');
		for (const cmd of ['code_checkpoint_before', 'code_checkpoint_after']) {
			expect(vi.mocked(invoke)).toHaveBeenCalledWith(cmd, {
				sessionId: s.id,
				turnAt: 2,
				workdir: '/proj',
				paths: ['a.ts']
			});
		}
	});

	it('counts as busy while the files go back, so nothing is sent meanwhile', async () => {
		const s = await twoTurns();
		// No turn runs in core while the files go back: what is sent is kept.
		const rewinding = s.rewind(1, { restoreFiles: true });
		expect(s.busy).toBe(true);
		await s.send('in between');
		await rewinding;
		expect(s.busy).toBe(false);
		expect(s.messages).toHaveLength(2);
		expect(turns).toHaveBeenCalledTimes(2);
		await vi.waitFor(() => expect(s.takeReturnedSteering()).toEqual(['in between']));
	});

	it('will not rewind while a turn runs, from a tool message, or in a read-only fork', async () => {
		const s = await twoTurns();
		const turn = heldTurn();
		turns.mockImplementationOnce(turn.impl);
		const sending = s.send('third');
		await turn.running;
		await expect(s.rewind(1, { restoreFiles: true })).rejects.toThrow(/turn/);
		await expect(s.planRewind(1)).rejects.toThrow(/turn/);
		turn.finish();
		await sending;
		s.messages = [...s.messages, { role: 'tool', tool_call_id: 'x', content: 'r' }];
		await expect(s.rewind(s.messages.length - 1, { restoreFiles: true })).rejects.toThrow();
		const fork = (await forkAndOpen(s.id, 1, 'readOnly'))!;
		await expect(fork.rewind(1, { restoreFiles: true })).rejects.toThrow(/read-only/);
		expect(vi.mocked(invoke)).not.toHaveBeenCalledWith('code_checkpoint_rewind', expect.anything());
	});
});

describe('sharing a folder', () => {
	async function answered() {
		const s = await newSession('/proj');
		turns.mockImplementationOnce(answers('first answer'));
		await s.send('first question');
		return s;
	}

	/** The session the last turn ran for, as the turn saw it. */
	const lastHost = () => turns.mock.calls.at(-1)![0];

	it('a read-only fork runs its turns read-only', async () => {
		const s = await answered();
		const fork = (await forkAndOpen(s.id, 1, 'readOnly'))!;
		expect(fork.readOnly).toBe(true);
		expect(fork.root).toBe('/proj');
		await fork.send('look around');
		expect(lastHost()).toMatchObject({ id: fork.id, readOnly: true });
		// The source can still write.
		await s.send('again');
		expect(lastHost()).toMatchObject({ id: s.id, readOnly: false });
	});

	it('a worktree fork runs its turns in its worktree', async () => {
		const s = await answered();
		db.folders.git.set('/wt/s2', {
			repo_root: '/wt/s2',
			branch: 'first-fork',
			head: 'abc1234',
			changed: 0,
			untracked: 0,
			linked_worktree: true,
			default_branch: 'main'
		});
		const fork = (await forkAndOpen(s.id, 1, 'worktree'))!;
		expect(fork.readOnly).toBe(false);
		expect(fork.root).toBe('/wt/s2');
		expect(fork.worktree).toBe('/wt/s2');
		await fork.refreshGit();
		expect(fork.git?.branch).toBe('first-fork');
		await fork.send('build it');
		expect(lastHost()).toMatchObject({ id: fork.id, root: '/wt/s2' });
	});

	it('tells the model when the branch changed between its turns', async () => {
		const s = await answered();
		const at = (branch: string) =>
			db.folders.git.set('/proj', {
				repo_root: '/proj',
				branch,
				head: 'abc1234',
				changed: 0,
				untracked: 0,
				linked_worktree: false,
				default_branch: 'main'
			});
		// The answered turn ran outside git; the repo appearing is news.
		at('bob');
		await s.send('first');
		expect(lastNotice()).toContain("The checked-out git branch is now 'bob'.");
		await s.send('second');
		expect(lastNotice()).toBeNull();
		// Switched from the branch menu between turns.
		at('sally');
		await s.send('which branch?');
		expect(lastNotice()).toContain("now 'sally' (it was 'bob')");
		expect(s.fileNotes.at(-1)?.text).toContain("now 'sally'");
		await s.send('again');
		expect(lastNotice()).toBeNull();
	});

	it('tells the model at the start of a turn what another session changed, once', async () => {
		const s = await answered();
		db.folders.notices = [
			{ session_id: 'other', title: 'Other', files: ['/proj/src/a.ts', '/proj/b.ts'], at: 5 }
		];
		await s.send('carry on');
		expect(lastNotice()).toMatch(
			/^Since your last turn, session 'Other' changed: src\/a\.ts, b\.ts/
		);
		// Shown above the message it came with, and not saved into it.
		expect(s.fileNotes).toEqual([{ text: expect.stringContaining('src/a.ts'), at: 2 }]);
		expect(storedThread(s.id)?.messages[2].content).toBe('carry on');
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('code_notices_take', {
			folder: '/proj',
			wslDistro: null,
			sessionId: s.id,
			since: 1
		});
		// Delivered: the next turn opens without it, from the time Rust gave.
		await s.send('more');
		expect(lastNotice()).toBeNull();
		expect(vi.mocked(invoke)).toHaveBeenCalledWith(
			'code_notices_take',
			expect.objectContaining({ since: 99 })
		);
	});

	it('takes the folder on its first write, records what it changed, and gives it back', async () => {
		const s = await newSession('/proj');
		turns.mockImplementationOnce(
			scripted(async (t) => {
				const guard = t.host.turnGuard!;
				expect(await guard.acquire()).toBeNull();
				expect(await guard.acquire()).toBeNull();
				guard.changed(['src/a.ts', '/proj/b.ts']);
				return answer('done');
			})
		);
		await s.send('edit');
		const leaseCalls = invokeCalls(vi.mocked(invoke), 'code_lease_take');
		expect(leaseCalls).toHaveLength(1);
		expect(leaseCalls[0]).toEqual({
			folder: '/proj',
			wslDistro: null,
			sessionId: s.id,
			title: ''
		});
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('code_notice_record', {
			folder: '/proj',
			wslDistro: null,
			sessionId: s.id,
			title: '',
			files: ['/proj/src/a.ts', '/proj/b.ts']
		});
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('code_lease_release', { sessionId: s.id });
	});

	it('refuses a write while another session holds the folder', async () => {
		const s = await newSession('/proj');
		db.folders.holder = 'Fix login';
		let refusal: string | null = null;
		turns.mockImplementationOnce(
			scripted(async (t) => {
				refusal = await t.host.turnGuard!.acquire();
			})
		);
		await s.send('edit');
		expect(refusal).toBe(
			'Another session (Fix login) is editing this folder right now; wait for it to finish, or work in a worktree.'
		);
		// Never held, so nothing to give back at the end of the turn.
		expect(vi.mocked(invoke)).not.toHaveBeenCalledWith('code_notice_record', expect.anything());
	});

	it('deletes a worktree session with its worktree when asked', async () => {
		const s = await answered();
		const fork = (await forkAndOpen(s.id, 1, 'worktree'))!;
		const done = await deleteSession(fork.id, { removeWorktree: fork.worktree });
		expect(done).toEqual({ worktree: { kind: 'removed' } });
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('code_git_worktree_remove', {
			path: '/wt/s2',
			wslDistro: null
		});
		expect(db.rows.has(fork.id)).toBe(false);
	});

	it('keeps the worktree when the removal fails', async () => {
		const s = await answered();
		const fork = (await forkAndOpen(s.id, 1, 'worktree'))!;
		vi.mocked(invoke).mockImplementation(
			invokeHandler((cmd, args) => {
				if (cmd === 'code_git_worktree_remove') throw 'git exploded';
				return db.handle(cmd, args);
			})
		);
		const done = await deleteSession(fork.id, { removeWorktree: '/wt/s2' });
		expect(done).toEqual({ worktree: { kind: 'kept', reason: 'git exploded' } });
	});
});

describe("the Shell's Open in Code", () => {
	it('opens a claimed session at the folder, as the active sub-tab, in the Code tab', async () => {
		setActiveTab('shell');
		await openCodeAt('/home/tim/app');
		const s = getActiveSession();
		expect(s?.root).toBe('/home/tim/app');
		expect(s?.messages).toEqual([]);
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('code_session_claim', { id: s?.id });
		expect(getActiveTab()).toBe('code');
	});
});

describe('a session whose folder is gone', () => {
	it('is marked when opened, runs no turn, and hands back what was sent', async () => {
		const s = await newSession('/gone');
		await closeSession(s.id);
		db.folders.missing.add('/gone');
		const again = (await openSession(s.id))!;
		await vi.waitFor(() => expect(again.folderMissing).toBe(true));
		await again.send('hello', { images: ['data:image/png;base64,x'] });
		expect(turns).not.toHaveBeenCalled();
		expect(again.messages).toEqual([]);
		expect(again.takeReturnedSteering()).toEqual(['hello']);
		expect(again.takeReturnedImages()).toEqual(['data:image/png;base64,x']);
	});

	it('is found gone as a turn starts, without saving anything', async () => {
		const s = await newSession('/proj');
		db.folders.missing.add('/proj');
		await s.send('hello');
		expect(s.folderMissing).toBe(true);
		expect(turns).not.toHaveBeenCalled();
		expect(s.messages).toEqual([]);
		expect(s.takeReturnedSteering()).toEqual(['hello']);
		expect(vi.mocked(invoke)).not.toHaveBeenCalledWith('code_session_save', expect.anything());
	});

	it('is marked once a turn that lost its folder ends, not during it', async () => {
		const s = await newSession('/proj');
		const turn = heldTurn();
		turns.mockImplementationOnce(turn.impl);
		const sending = s.send('go');
		await turn.running;
		db.folders.missing.add('/proj');
		await s.checkFolder();
		expect(s.folderMissing).toBe(false);
		turn.finish();
		await sending;
		await vi.waitFor(() => expect(s.folderMissing).toBe(true));
		// The turn itself was saved as usual.
		expect(storedThread(s.id)!.messages.map((m) => m.role)).toEqual(['user', 'assistant']);
	});

	it('is checked again when the session is activated', async () => {
		const a = await newSession('/a');
		await newSession('/b');
		db.folders.missing.add('/a');
		setActiveSession(a.id);
		await vi.waitFor(() => expect(a.folderMissing).toBe(true));
		db.folders.missing.delete('/a');
		setActiveSession(a.id);
		await vi.waitFor(() => expect(a.folderMissing).toBe(false));
	});

	it('checks and moves a WSL session inside its distro', async () => {
		const s = await newSession('/home/tim/proj', { wslDistro: 'Ubuntu' });
		expect(s.wslDistro).toBe('Ubuntu');
		await s.checkFolder();
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('code_folder_exists', {
			path: '/home/tim/proj',
			wslDistro: 'Ubuntu'
		});
		await s.moveTo('/home/tim/other', 'Debian');
		expect(s.root).toBe('/home/tim/other');
		expect(s.wslDistro).toBe('Debian');
	});

	it('can be pointed at another folder, and then works there', async () => {
		const s = await newSession('/gone');
		db.folders.missing.add('/gone');
		await s.checkFolder();
		expect(s.folderMissing).toBe(true);
		await s.moveTo('/found');
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('code_session_set_root', {
			id: s.id,
			root: '/found',
			wslDistro: null
		});
		expect(s.root).toBe('/found');
		expect(s.folderMissing).toBe(false);
		let ranIn: string | null = null;
		turns.mockImplementationOnce(scripted((t) => void (ranIn = t.host.root)));
		await s.send('hi');
		expect(ranIn).toBe('/found');
		// A folder that isn't there either is refused.
		await expect(s.moveTo('/gone')).rejects.toThrow('No such folder');
		expect(s.root).toBe('/found');
	});
});

describe('a turn stopped before core takes it', () => {
	it('goes idle without keeping or saving anything of it', async () => {
		const s = await newSession('/proj');
		await s.send('hello');
		const saves = () =>
			vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === 'code_session_save').length;
		const savedBefore = saves();
		db.folders.notices = [{ session_id: 'o', title: 'Other', files: ['/proj/a.ts'], at: 5 }];
		db.folders.now = 150;
		const turn = heldTurn({ admitted: false });
		turns.mockImplementationOnce(turn.impl);
		const sending = s.send('next thing', { images: ['data:image/png;base64,y'] });
		await turn.running;
		// Core has no turn to give it to yet.
		db.steer.taken = false;
		await s.send('and this');
		// Kept for the turn, which core never takes.
		expect(s.returnedSteering).toEqual([]);
		s.stop();
		await sending;
		expect(s.status).toBe('idle');
		expect(s.lastError).toBeNull();
		// Nothing of it stays or is saved; what was typed goes back to the box.
		expect(s.messages.map((m) => m.content)).toEqual(['hello', 'ok']);
		expect(s.fileNotes).toEqual([]);
		expect(saves()).toBe(savedBefore);
		expect(s.takeReturnedSteering()).toEqual(['next thing\n\nand this']);
		expect(s.takeReturnedImages()).toEqual(['data:image/png;base64,y']);
		// The note it would have opened with is still news to the next turn.
		await s.send('again');
		expect(lastTake()).toMatchObject({ since: 99 });
	});

	it('runs normally once core takes it', async () => {
		const s = await newSession('/proj');
		const turn = heldTurn({ admitted: false });
		turns.mockImplementationOnce(turn.impl);
		const sending = s.send('hi');
		(await turn.running).admit();
		turn.finish('ok');
		await sending;
		expect(s.messages.map((m) => m.role)).toEqual(['user', 'assistant']);
	});
});

describe('notices across a restart', () => {
	it('saves what the agent was told with the turn, and starts from it when loaded', async () => {
		const s = await newSession('/proj');
		db.folders.git.set('/proj', {
			repo_root: '/proj',
			branch: 'bob',
			head: 'abc1234',
			changed: 0,
			untracked: 0,
			linked_worktree: false
		});
		await s.send('first');
		const row = db.rows.get(s.id)!;
		expect(row.notices_seen_at).toBe(99);
		expect(row.agent_branch).toBe('bob');

		// The app restarts; meanwhile the branch was switched.
		await closeSession(s.id);
		db.folders.git.set('/proj', { ...(db.folders.git.get('/proj') as object), branch: 'sally' });
		const again = (await openSession(s.id))!;
		await again.send('which branch?');
		expect(lastTake()).toMatchObject({ since: 99 });
		expect(lastNotice()).toContain("now 'sally' (it was 'bob')");
	});

	it('tells a loaded session nothing new when its branch is as it was', async () => {
		const s = await newSession('/proj');
		db.rows.get(s.id)!.agent_branch = 'bob';
		await closeSession(s.id);
		db.folders.git.set('/proj', {
			repo_root: '/proj',
			branch: 'bob',
			head: 'abc1234',
			changed: 0,
			untracked: 0,
			linked_worktree: false
		});
		const again = (await openSession(s.id))!;
		await again.send('go');
		expect(lastNotice()).toBeNull();
	});
});

describe('moving windows with unsent input', () => {
	it('carries the input box’s text and images to the next window', async () => {
		const s = await newSession('/proj');
		const unregister = s.setDraftReader(() => ({
			text: 'half a thought',
			images: ['data:image/png;base64,z']
		}));
		expect(await handOffSession(s.id)).toBe(true);
		unregister();
		expect(JSON.parse(db.handoffs.get(s.id)!).draft).toEqual({
			text: 'half a thought',
			images: ['data:image/png;base64,z']
		});
		const again = (await openSession(s.id))!;
		expect(again.takePrefill()).toEqual({
			text: 'half a thought',
			images: ['data:image/png;base64,z']
		});
	});

	it('carries nothing for an empty box', async () => {
		const s = await newSession('/proj');
		s.setDraftReader(() => ({ text: '  ', images: [] }));
		await handOffSession(s.id);
		const again = (await openSession(s.id))!;
		expect(again.prefill).toBeNull();
	});
});

describe('a long Code session', () => {
	it('summarises older turns before a turn, keeps the transcript, and saves the summary', async () => {
		const s = await newSession('/proj');
		let compactingSeen = false;
		mocks.chatCompletion.mockReset().mockImplementation(async () => {
			compactingSeen = s.compacting;
			return { content: 'Earlier: read the parser.' };
		});
		// Each answer is about a third of the 8K window.
		turns.mockImplementation(compactsFirst(answers('x'.repeat(6000))));
		for (let i = 0; i < 4; i++) await s.send(`step ${i}`);

		expect(mocks.chatCompletion).toHaveBeenCalled();
		expect(compactingSeen).toBe(true);
		expect(s.compacting).toBe(false);
		expect(s.messages).toHaveLength(8);
		const c = s.compaction!;
		expect(c.summary).toBe('Earlier: read the parser.');
		expect(s.messages[c.at].role).toBe('user');

		expect(storedThread(s.id)?.compaction).toEqual(c);
		await closeSession(s.id);
		const again = (await openSession(s.id))!;
		expect(again.compaction).toEqual(c);
		expect(again.messages).toEqual(s.messages);
	});

	it('/compact summarises now, with what to keep, and says when there is nothing', async () => {
		const s = await newSession('/proj');
		mocks.chatCompletion.mockReset().mockResolvedValue({ content: 'Short so far.' });
		expect(await s.compactNow()).toBe('nothing');
		expect(mocks.chatCompletion).not.toHaveBeenCalled();

		// Two big turns: the window has room, but /compact needs none of it.
		turns.mockImplementation(answers('x'.repeat(3000)));
		await s.send('one');
		await s.send('two');
		mocks.chatCompletion.mockClear();
		expect(await s.compactNow('the API notes')).toBe('compacted');
		const req = mocks.chatCompletion.mock.calls[0][0] as { messages: ChatMessage[] };
		expect(String(req.messages[1].content)).toContain('The user asks you to keep: the API notes');
		expect(s.compaction?.summary).toBe('Short so far.');
		expect(s.status).toBe('idle');
		expect(storedThread(s.id)?.compaction).toEqual(s.compaction);
	});

	it('/compact reports a failure and hands back what was typed meanwhile', async () => {
		const s = await newSession('/proj');
		turns.mockImplementation(answers('x'.repeat(3000)));
		await s.send('one');
		await s.send('two');
		// No turn runs in core while the window summarises: it takes no steering.
		db.steer.taken = false;
		mocks.chatCompletion.mockReset().mockImplementation(async () => {
			await s.send('typed while summarising');
			throw new Error('500');
		});
		expect(await s.compactNow()).toBe('failed');
		expect(s.lastError).toContain("Couldn't summarise");
		expect(s.compaction).toBeNull();
		expect(s.status).toBe('idle');
		await vi.waitFor(() => expect(s.takeReturnedSteering()).toEqual(['typed while summarising']));
	});

	it('sends what was said aloud while it summarised, unless the user stopped that', async () => {
		for (const stopped of [false, true]) {
			const s = await newSession('/proj');
			turns.mockImplementation(answers('x'.repeat(3000)));
			await s.send('one');
			await s.send('two');
			mocks.chatCompletion.mockReset().mockImplementation(async () => {
				await s.send('typed');
				await s.say('and now the tests');
				if (stopped) s.stop();
				return { content: 'Short so far.' };
			});
			await s.compactNow();
			await vi.waitFor(() => expect(s.status).toBe('idle'));
			const asked = s.messages.filter((m) => m.role === 'user').map((m) => m.content);
			expect(asked.slice(2)).toEqual(stopped ? [] : ['and now the tests']);
			expect(s.takeReturnedSteering()).toEqual(
				stopped ? ['typed', 'and now the tests'] : ['typed']
			);
		}
	});

	it('runs the turn as before when the summary fails', async () => {
		const s = await newSession('/proj');
		mocks.chatCompletion.mockReset().mockRejectedValue(new Error('500'));
		turns.mockImplementation(compactsFirst(answers('x'.repeat(6000))));
		for (let i = 0; i < 4; i++) await s.send(`step ${i}`);
		expect(mocks.chatCompletion).toHaveBeenCalled();
		expect(s.compaction).toBeNull();
		expect(s.lastError).toBeNull();
		expect(s.messages).toHaveLength(8);
	});
});

describe('CodeSession mid-turn checkpoints', () => {
	it('pauses at a checkpoint core asks, ignores empty send, and resumes with what the user sends', async () => {
		const s = await newSession('/proj');
		let resolved: unknown = null;
		turns.mockImplementationOnce(
			scripted(async (t) => {
				resolved = await t.askCheckpoint({
					kind: 'step_limit',
					stepsTaken: 10,
					stepBudget: 10,
					stepIncrement: 10
				});
				return answer('done after steer');
			})
		);

		const turn = s.send('refactor module');
		await vi.waitFor(() => expect(s.pauseCheckpoint?.kind).toBe('step_limit'));

		// Empty send is ignored and keeps the checkpoint open.
		await s.send('   ');
		expect(s.pauseCheckpoint?.kind).toBe('step_limit');

		// Non-empty send answers the checkpoint with steering instead of steering core.
		await s.send('focus on src/a.ts');
		await turn;

		expect(resolved).toEqual({
			action: 'continue',
			steering: { text: 'focus on src/a.ts', images: [] }
		});
		expect(invokeCalls(vi.mocked(invoke), 'code_steer_turn')).toEqual([]);
		expect(s.pauseCheckpoint).toBeNull();
		expect(s.steering).toEqual([]);
		expect(Object.keys(s.messageStops)).toHaveLength(0);
	});

	it('resolves via resolveCheckpoint button action and clears cleanly on stop()', async () => {
		const s = await newSession('/proj');
		let decision: unknown = null;
		turns.mockImplementationOnce(
			scripted(async (t) => {
				decision = await t.askCheckpoint({
					kind: 'step_limit',
					stepsTaken: 5,
					stepBudget: 5,
					stepIncrement: 5
				});
				return answer('wrapped');
			})
		);

		const turn = s.send('check files');
		await vi.waitFor(() => expect(s.pauseCheckpoint?.kind).toBe('step_limit'));
		s.resolveCheckpoint({ action: 'wrap_up' });
		await turn;
		expect(decision).toEqual({ action: 'wrap_up' });
		expect(Object.keys(s.messageStops)).toHaveLength(0);

		// Stopping while paused aborts cleanly and clears pauseCheckpoint.
		turns.mockImplementationOnce(
			scripted(async (t) => {
				await t.askCheckpoint({
					kind: 'stuck',
					reason: 'error_streak',
					detail: '6 consecutive tool errors',
					stepsTaken: 6
				});
			})
		);
		const turn2 = s.send('try again');
		await vi.waitFor(() => expect(s.pauseCheckpoint?.kind).toBe('stuck'));
		s.stop();
		await turn2;
		expect(s.pauseCheckpoint).toBeNull();
		expect(s.lastError).toBe('Stopped.');
	});
});
