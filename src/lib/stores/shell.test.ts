import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';

// Isolate the store from the Tauri boundary and the agent turn machinery —
// here we're testing the registry + per-session state independence, not the
// inference pipeline.
vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({}, undefined)
);

// The turn runs in haruspex-core: `awaitCoreTurn` is where the store waits on
// it, and a test scripts what core does there.
const coreTurn = vi.hoisted(() => vi.fn());
vi.mock('#lib/stores/chat/coreDriver.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/stores/chat/coreDriver.ts')>()),
	awaitCoreTurn: coreTurn
}));
// What the window hosts for the turn.
const hosted = vi.hoisted(() =>
	vi.fn<(turn: Record<string, unknown>) => { desktop: null; end: () => void }>(() => ({
		desktop: null,
		end: () => {}
	}))
);
vi.mock('#lib/shell/hostedTurn.ts', () => ({ startShellHostedTurn: hosted }));
// Wrapped, so a test can see the prompt the window measures a turn by.
const compaction = vi.hoisted(() => ({ due: vi.fn() }));
vi.mock('#lib/code/compaction.ts', async (importOriginal) => {
	const real = await importOriginal<typeof import('#lib/code/compaction.ts')>();
	compaction.due.mockImplementation(real.compactionDue);
	return { ...real, compactionDue: compaction.due };
});

// The builder echoes the mode and the repo's instructions so a test can see
// them arrive.
// The terminal note is off unless a test turns it on (`terminalNote.on`).
const terminalNote = vi.hoisted(() => ({ on: false }));
vi.mock('#lib/shell/systemPrompt.ts', () => ({
	buildShellSystemPrompt: (opts: { projectInstructions?: string; fullAccess?: boolean }) => ({
		role: 'system',
		content: `${opts.fullAccess ? 'full-sys' : 'sys'}${opts.projectInstructions ?? ''}`
	}),
	shellTerminalNote: (now: { currentCwd: string | null }) =>
		terminalNote.on ? `The terminal now:\nCurrent working directory: ${now.currentCwd}` : null
}));

const bridge = vi.hoisted(() => ({ openCodeAt: vi.fn(async (root: string) => void root) }));
vi.mock('#lib/code/bridge.ts', () => bridge);

vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({
			shellFullAccessDefault: false,
			shellMaxIterations: 33,
			shellMaxIterationsEnabled: true,
			maxResponseTokensFileWrite: 65536,
			shellHistoryTurnsForPrompt: 3,
			shellMaxBytesPerCapture: 1000,
			contextSize: 8192,
			inferenceBackend: { mode: 'local' },
			skills: { extraDirs: [], disabled: [], autonomous: 'auto', trustedRepos: {} }
		}),
		// Read by resolveBackendDescriptor, which the shell store now uses for
		// the turn's context size.
		getActiveLocalModelFilename: () => '',
		getApiKeyValue: () => undefined
	})
);

vi.mock('#lib/agent/tools/index.ts', () => ({ getDisplayLabel: () => 'tool' }));
// Repo trust and AGENTS.md have their own tests (skills/turn.test.ts); here the
// shell is outside any trusted repo unless a test says otherwise, so no turn
// waits on the trust prompt.
const project = vi.hoisted(() => ({
	shellProject: vi.fn<(cwd: string | null) => Promise<{ root: string | null; agentsMd: unknown }>>(
		async () => ({ root: null, agentsMd: null })
	),
	knownShellProject: vi.fn<
		(cwd: string | null) => Promise<{ root: string | null; agentsMd: unknown }>
	>(async () => ({ root: null, agentsMd: null })),
	setRepoTrusted: vi.fn()
}));
vi.mock('#lib/skills/project.ts', () => project);
// Wrapped, not replaced, so a test can see which repo's skills a turn asked for.
const skillsTurn = vi.hoisted(() => ({ prepareTurnSkills: vi.fn() }));
vi.mock('#lib/skills/turn.ts', async (importOriginal) => {
	const real = await importOriginal<typeof import('#lib/skills/turn.ts')>();
	skillsTurn.prepareTurnSkills.mockImplementation(real.prepareTurnSkills);
	return { ...real, prepareTurnSkills: skillsTurn.prepareTurnSkills };
});
vi.mock('#lib/agent/contextBudget.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/agent/contextBudget.ts')>()),
	describeContextManaged: () => 'managed'
}));
vi.mock('#lib/debugLog.ts', async (importOriginal) =>
	(await import('#lib/testing/debugLog.ts')).mockDebugLog(importOriginal)
);

import { invoke } from '@tauri-apps/api/core';
import {
	ShellSession,
	createShellSession,
	closeShellSession,
	detachShellSession,
	reattachShellSession,
	setActiveShell,
	getShellSessions,
	getActiveShellSession,
	getActiveShellId,
	ensureShellSession
} from '#lib/stores/shell.svelte.ts';
import {
	approveSession,
	isSessionApproved,
	resetSessionApproval,
	SHELL_APPROVAL_KEY
} from '#lib/stores/codeCommandApproval.svelte.ts';
import { setPtyBusy } from '#lib/stores/shellPtyBusy.svelte.ts';
import { UNANSWERED_NOTICE, type ChatMessage } from '#lib/api.ts';
import { invokeRouter } from '#lib/testing/invoke.ts';
import { promptSessionCheckpoint } from '#lib/agent/checkpointGate.ts';
import { STOPPED_CALL_RESULT } from '#lib/stores/code/coreOutcome.ts';

/**
 * The prompt the window measured turn `n` (0-based) by, to see whether the
 * thread needs a summary: the same shape as the one core builds.
 */
function measuredPrompt(n = -1): ChatMessage[] {
	return compaction.due.mock.calls.at(n)![0] as ChatMessage[];
}

/** Start the last turn as core would be asked to, and return the request. */
async function sentToCore(): Promise<Record<string, unknown>> {
	vi.mocked(invoke).mockResolvedValueOnce({ turnId: 't1' });
	const opts = coreTurn.mock.calls.at(-1)![0] as { startTurn: () => Promise<string> };
	expect(await opts.startTurn()).toBe('t1');
	const call = vi.mocked(invoke).mock.calls.findLast((c) => c[0] === 'shell_send_turn')!;
	return (call[1] as { req: Record<string, unknown> }).req;
}

beforeEach(() => {
	// Drain the module-level registry between tests.
	for (const s of [...getShellSessions()]) closeShellSession(s.id);
	coreTurn.mockReset();
	coreTurn.mockResolvedValue('done');
	hosted.mockClear();
	compaction.due.mockClear();
	vi.mocked(invoke).mockClear();
	resetSessionApproval(SHELL_APPROVAL_KEY);
});

describe('command approval', () => {
	it('newChat re-arms the per-command approval ("allow for session" does not leak)', () => {
		const s = createShellSession();
		approveSession(SHELL_APPROVAL_KEY);
		expect(isSessionApproved(SHELL_APPROVAL_KEY)).toBe(true);
		s.newChat();
		expect(isSessionApproved(SHELL_APPROVAL_KEY)).toBe(false);
	});
});

describe('shell registry', () => {
	it('creates sessions with monotonic names and activates the newest', () => {
		const a = createShellSession();
		const b = createShellSession();
		expect(getShellSessions()).toHaveLength(2);
		expect(a.name).not.toBe(b.name);
		expect(getActiveShellId()).toBe(b.id);
		expect(getActiveShellSession()).toBe(b);
	});

	it('switches the active session', () => {
		const a = createShellSession();
		createShellSession();
		setActiveShell(a.id);
		expect(getActiveShellSession()).toBe(a);
	});

	it('ignores setActiveShell for unknown ids', () => {
		const a = createShellSession();
		setActiveShell('does-not-exist');
		expect(getActiveShellSession()).toBe(a);
	});

	it('closing the active session activates a neighbour', () => {
		const a = createShellSession();
		const b = createShellSession();
		const c = createShellSession();
		setActiveShell(b.id);
		closeShellSession(b.id);
		expect(getShellSessions().map((s) => s.id)).toEqual([a.id, c.id]);
		// Neighbour at the same index (c) takes over.
		expect(getActiveShellId()).toBe(c.id);
	});

	it('ensureShellSession reuses the active one or creates the first', () => {
		expect(getShellSessions()).toHaveLength(0);
		const first = ensureShellSession();
		expect(getShellSessions()).toHaveLength(1);
		expect(ensureShellSession()).toBe(first);
	});
});

describe('ShellSession state independence', () => {
	it('keeps sidebar/chat state separate per session', () => {
		const a = createShellSession();
		const b = createShellSession();
		a.setSidebarOpen(true);
		expect(a.sidebarOpen).toBe(true);
		expect(b.sidebarOpen).toBe(false);

		a.messages = [{ role: 'user', content: 'hi' }];
		expect(b.messages).toHaveLength(0);
	});

	it('newChat clears the thread', () => {
		const a = new ShellSession('shell-x', 'Shell X');
		a.messages = [{ role: 'user', content: 'hi' }];
		a.lastError = 'boom';
		a.newChat();
		expect(a.messages).toHaveLength(0);
		expect(a.lastError).toBeNull();
	});

	it('submitShell appends user+assistant turns and only touches its own session', async () => {
		const a = createShellSession();
		const b = createShellSession();
		await a.submitShell({
			body: 'why is disk full?',
			sessionContext: {} as never,
			currentCwd: '/home',
			recentHistory: []
		});
		expect(coreTurn).toHaveBeenCalledTimes(1);
		expect(a.messages.map((m) => m.role)).toEqual(['user', 'assistant']);
		expect(a.isSubmitting).toBe(false);
		expect(b.messages).toHaveLength(0);
	});

	it("puts the terminal's state on the newest message, sent but not saved", async () => {
		terminalNote.on = true;
		const a = createShellSession();
		const ask = (body: string, cwd: string) =>
			a.submitShell({ body, sessionContext: {} as never, currentCwd: cwd, recentHistory: [] });
		await ask('first', '/home');
		await ask('second', '/srv');
		terminalNote.on = false;
		const sent = [measuredPrompt(0), measuredPrompt(1)];

		// The system prompt is the same whatever the cwd, so it stays cached.
		expect(sent[1][0]).toEqual(sent[0][0]);
		// Only the newest message carries the note, with that turn's cwd.
		expect(String(sent[1].at(-1)!.content)).toContain('Current working directory: /srv');
		expect(String(sent[1][1].content)).not.toContain('Current working directory');
		expect(String(sent[1][1].content)).toContain('first');
		// The saved thread keeps what was typed.
		expect(a.messages.map((m) => String(m.content))).not.toContain(
			expect.stringContaining('working directory')
		);
	});

	it('tells the next turn that the user stopped the one before', async () => {
		coreTurn.mockRejectedValueOnce(new DOMException('Aborted', 'AbortError'));
		const a = createShellSession();
		const ask = (body: string) =>
			a.submitShell({ body, sessionContext: {} as never, currentCwd: '/home', recentHistory: [] });
		await ask('run the long build');
		expect(a.lastError).toBe('Cancelled.');
		await ask('what next?');
		expect((await sentToCore()).content).toContain(UNANSWERED_NOTICE);
	});

	it('Stop works while the turn is still being built', async () => {
		let answer: (p: { root: string | null; agentsMd: unknown }) => void = () => {};
		project.shellProject.mockImplementationOnce(() => new Promise((r) => (answer = r)));
		const a = createShellSession();
		const sent = a.submitShell({
			body: 'x',
			sessionContext: {} as never,
			currentCwd: '/home',
			recentHistory: []
		});
		await vi.waitFor(() => expect(project.shellProject).toHaveBeenCalled());
		a.cancelTurn();
		answer({ root: null, agentsMd: null });
		await sent;
		expect(coreTurn).not.toHaveBeenCalled();
		expect(a.isSubmitting).toBe(false);
		expect(a.lastError).toBe('Cancelled.');
	});

	it('releases the prompt when building the turn fails', async () => {
		project.shellProject.mockRejectedValueOnce(new Error('no such folder'));
		const a = createShellSession();
		await a.submitShell({
			body: 'x',
			sessionContext: {} as never,
			currentCwd: '/gone',
			recentHistory: []
		});
		expect(a.isSubmitting).toBe(false);
		expect(a.lastError).toBe('no such folder');
	});

	it('submitShell is a no-op while a turn is already running', async () => {
		const a = createShellSession();
		a.isSubmitting = true;
		await a.submitShell({
			body: 'x',
			sessionContext: {} as never,
			currentCwd: null,
			recentHistory: []
		});
		expect(coreTurn).not.toHaveBeenCalled();
	});
});

describe('rendered-thread trimming', () => {
	it('bounds the thread: older turns trimmed behind a note, the recent window kept', async () => {
		const s = createShellSession();
		// 20 turns × 2 entries reach the 40-entry cap on the last one: one note
		// and the last 8 prose bubbles (4 exchanges) are left.
		for (let i = 0; i < 20; i++) {
			await s.submitShell({
				body: `q${i}`,
				sessionContext: {} as never,
				currentCwd: '/',
				recentHistory: []
			});
		}

		expect(s.messages[0].role).toBe('system');
		expect(String(s.messages[0].content)).toContain('trimmed');
		expect(s.messages).toHaveLength(9);
		expect(s.messages[1]).toMatchObject({ role: 'user', content: 'q16' });
		// The newest turn is intact at the tail.
		expect(s.messages.at(-1)).toMatchObject({ role: 'assistant', content: 'done' });
	});

	it('never trims a short session', async () => {
		const s = createShellSession();
		for (let i = 0; i < 5; i++) {
			await s.submitShell({
				body: `q${i}`,
				sessionContext: {} as never,
				currentCwd: '/',
				recentHistory: []
			});
		}
		expect(s.messages.every((m) => m.role !== 'system')).toBe(true);
		expect(s.messages).toHaveLength(10);
	});
});

describe('command auto-attach de-duplication', () => {
	function bindCtx(session: ShellSession, sessionId: number) {
		session.bindSession({
			sessionId,
			context: {} as never,
			getSelection: () => '',
			restart: async () => {},
			serialize: () => ''
		});
	}

	// Drives invoke by command name so we can vary completed_total per turn and
	// observe the limits shell_get_recent_commands is called with. When
	// `state.pending` is set, the mock appends an in-flight region the way the
	// backend's capture_recent_commands_with_pending does — so a query asked
	// mid-`ssh`-session still has the session scrollback attached.
	function installInvoke(state: {
		completedTotal: number;
		recentLimits: number[];
		pending?: string;
		pendingFroms?: number[];
	}) {
		vi.mocked(invoke).mockImplementation(
			invokeRouter(
				{
					shell_get_context: () => ({
						context: {},
						current_cwd: '/home/tim',
						marker_count: 9,
						completed_commands: 2,
						completed_total: state.completedTotal
					}),
					shell_get_recent_history: [],
					shell_get_recent_commands: (a) => {
						const args = a as { limit: number; pendingFrom?: number };
						state.recentLimits.push(args.limit);
						const regions = Array.from({ length: args.limit }, () => ({
							commandLine: 'cat hangman.py',
							output: 'print("x")',
							exitCode: 0 as number | null,
							cwd: '/home/tim',
							truncated: false,
							pending: false,
							outputStart: 0,
							outputEnd: 0
						}));
						if (state.pending !== undefined) {
							// Stand in for the Rust watermark slice: offsets are string
							// indices here, and the backend returns only what has arrived
							// since `pendingFrom`.
							const from = args?.pendingFrom ?? 0;
							state.pendingFroms?.push(from);
							regions.push({
								commandLine: 'ssh server',
								output: state.pending.slice(from),
								exitCode: null,
								cwd: '/home/tim',
								truncated: false,
								pending: true,
								outputStart: from,
								outputEnd: state.pending.length
							});
						}
						return regions;
					}
				},
				undefined
			)
		);
	}

	afterEach(() => {
		vi.mocked(invoke).mockReset();
		vi.mocked(invoke).mockResolvedValue(undefined);
	});

	it('attaches captured commands once, then not again until new ones finish', async () => {
		const state = { completedTotal: 2, recentLimits: [] as number[] };
		installInvoke(state);
		const s = createShellSession();
		bindCtx(s, 11);

		// Turn 1: 2 commands finished → attach (capped at the limit of 3 → 2).
		await s.submitChatMessage('what tools do you have available?');
		expect(state.recentLimits).toEqual([2]);
		expect(s.messages[0].content).toContain('Recent shell activity');
		expect(s.messages[0].content).toContain('what tools do you have available?');

		// Turn 2: nothing new finished → the backend is still polled (limit 0, to
		// catch any in-flight command), but with no pending region it returns
		// nothing, so no completed commands are re-attached — just the question.
		await s.submitChatMessage('what about now?');
		expect(state.recentLimits).toEqual([2, 0]);
		expect(s.messages[2].content).toBe('what about now?');

		// Turn 3: one more command finished → attach only that new one.
		state.completedTotal = 3;
		await s.submitChatMessage('and now?');
		expect(state.recentLimits).toEqual([2, 0, 1]); // min(limit, 3 - 2) = 1
		expect(s.messages[4].content).toContain('Recent shell activity');
	});

	it('sends a /name skill between the shell activity and the question', async () => {
		installInvoke({ completedTotal: 1, recentLimits: [] });
		const s = createShellSession();
		bindCtx(s, 11);
		const skill = {
			name: 'triage',
			body: 'Check the logs first.',
			dir: null,
			compatibility: null,
			files: [],
			filesTruncated: false,
			needs: [],
			buildsOn: null
		};
		await s.submitChatMessage('/triage nginx is down', [], skill);
		const content = String(s.messages[0].content);
		expect(content.indexOf('Recent shell activity')).toBeLessThan(
			content.indexOf('<skill_content name="triage">')
		);
		expect(content.endsWith('/triage nginx is down')).toBe(true);
	});

	it('adds a /skills note without a turn', () => {
		const s = createShellSession();
		s.addLocalNote('Skills you can run: …');
		expect(s.messages).toEqual([{ role: 'assistant', content: 'Skills you can run: …' }]);
		expect(coreTurn).not.toHaveBeenCalled();
	});

	it('attaches an in-flight command (e.g. an ssh session) even when none completed', async () => {
		// User is sitting inside `ssh server`: no command has *completed* since
		// the last attach, but the in-flight session's scrollback is exactly what
		// the question is about. It must still be attached.
		const state = {
			completedTotal: 2,
			recentLimits: [] as number[],
			pending: 'remote-host$ uname -a\nLinux remote-host 6.1.0\n'
		};
		installInvoke(state);
		const s = createShellSession();
		bindCtx(s, 12);

		await s.submitChatMessage('connecting...');
		expect(state.recentLimits).toEqual([2]);
		const q1 = s.messages[0].content;
		expect(q1).toContain('Recent shell activity');
		expect(q1).toContain('ssh server');
		expect(q1).toContain('Linux remote-host');
		expect(q1).toContain('still running, no exit code yet');
	});

	it('sends only remote output that arrived since the last turn', async () => {
		// An ssh session is ONE command whose output grows for as long as it
		// runs. Re-sending all of it every turn spent the capture budget on a
		// transcript already in the chat history — and since the budget trim is
		// head+tail, the recent work being asked about was what got squeezed.
		const state = {
			completedTotal: 2,
			recentLimits: [] as number[],
			pendingFroms: [] as number[],
			pending: 'BusyBox v1.36 (OpenWrt)\n'
		};
		installInvoke(state);
		const s = createShellSession();
		bindCtx(s, 13);

		await s.submitChatMessage('what box is this?');
		expect(state.pendingFroms).toEqual([0]);
		expect(s.messages[0].content).toContain('BusyBox v1.36');

		// The remote emits more while the user reads the answer.
		const banner = state.pending;
		state.pending += 'root@OpenWrt:~# dmesg | tail\nusb 1-1: new device\n';
		await s.submitChatMessage('anything in dmesg?');
		expect(state.pendingFroms).toEqual([0, banner.length]);
		const q2 = s.messages[2].content;
		expect(q2).toContain('usb 1-1: new device');
		// The banner is already in the thread from turn 1 — not re-sent.
		expect(q2).not.toContain('BusyBox v1.36');

		// Nothing new since: no shell-activity block at all, just the question.
		await s.submitChatMessage('still nothing?');
		expect(s.messages[4].content).toBe('still nothing?');
	});

	it('re-sends the in-flight command in full for an explicit context dump', async () => {
		// "Submit context" is the user saying "send what is on screen NOW", so it
		// ignores the watermark the way it already ignores the completed-command one.
		const state = {
			completedTotal: 2,
			recentLimits: [] as number[],
			pendingFroms: [] as number[],
			pending: 'BusyBox v1.36 (OpenWrt)\n'
		};
		installInvoke(state);
		const s = createShellSession();
		bindCtx(s, 14);

		await s.submitChatMessage('what box is this?');
		await s.submitRecentCommands();
		expect(state.pendingFroms).toEqual([0, 0]);
		expect(s.messages[2].content).toContain('BusyBox v1.36');
	});

	it('resets the in-flight watermark when the thread is cleared', async () => {
		const state = {
			completedTotal: 2,
			recentLimits: [] as number[],
			pendingFroms: [] as number[],
			pending: 'BusyBox v1.36 (OpenWrt)\n'
		};
		installInvoke(state);
		const s = createShellSession();
		bindCtx(s, 15);

		await s.submitChatMessage('what box is this?');
		// A new thread carries none of the old history, so the in-flight output
		// has to go out from the start again.
		s.newChat();
		await s.submitChatMessage('what box is this?');
		expect(state.pendingFroms).toEqual([0, 0]);
		expect(s.messages[0].content).toContain('BusyBox v1.36');
	});
});

describe('detach / re-attach', () => {
	function bind(session: ShellSession, ptyId: number) {
		session.bindSession({
			sessionId: ptyId,
			context: {} as never,
			getSelection: () => '',
			restart: async () => {},
			serialize: () => ''
		});
	}

	it('closeShellSession kills the bound PTY', () => {
		const a = createShellSession();
		bind(a, 42);
		closeShellSession(a.id);
		expect(invoke).toHaveBeenCalledWith('shell_kill', { sessionId: 42 });
		expect(getShellSessions()).toHaveLength(0);
	});

	it('detachShellSession removes the tab WITHOUT killing the PTY', () => {
		const a = createShellSession();
		const b = createShellSession();
		bind(b, 7);
		detachShellSession(b.id);
		expect(invoke).not.toHaveBeenCalledWith('shell_kill', expect.anything());
		expect(getShellSessions().map((s) => s.id)).toEqual([a.id]);
		expect(getActiveShellId()).toBe(a.id);
	});

	it('reattachShellSession adds an attach-mode session and takes its chat', () => {
		const s = reattachShellSession(99, 'Shell 99');
		expect(s).not.toBeNull();
		expect(s!.attachPtyId).toBe(99);
		expect(getActiveShellSession()).toBe(s);
		expect(invoke).toHaveBeenCalledWith('shell_take_chat', { sessionId: 99 });
	});

	it('reattachShellSession is idempotent for a PTY already present', () => {
		reattachShellSession(99);
		const second = reattachShellSession(99);
		expect(second).toBeNull();
		expect(getShellSessions().filter((s) => s.attachPtyId === 99)).toHaveLength(1);
	});
});

/**
 * Typing into the shell mid-turn can corrupt the agent's next command, but the
 * block has to be narrow: while the agent's command is actually running, the
 * user's keystrokes are the only way to answer a sudo/[y/N]/credential prompt.
 */
describe('terminal input blocking', () => {
	function fullAccessSession() {
		const s = new ShellSession('shell-1', 'Shell 1');
		s.fullAccess = true;
		s.bindSession({ sessionId: 42 } as never);
		return s;
	}

	afterEach(() => setPtyBusy(42, null));

	it('blocks while a Full-access turn is between commands', () => {
		const s = fullAccessSession();
		s.isSubmitting = true;
		expect(s.terminalInputBlocked).toBe(true);
	});

	it('allows input while the agent command is running, so prompts can be answered', () => {
		const s = fullAccessSession();
		s.isSubmitting = true;
		setPtyBusy(42, 'sudo apt install foo');
		expect(s.terminalInputBlocked).toBe(false);
	});

	it('never blocks in Read-only', () => {
		const s = fullAccessSession();
		s.fullAccess = false;
		s.isSubmitting = true;
		expect(s.terminalInputBlocked).toBe(false);
	});

	it('never blocks when no turn is in flight', () => {
		const s = fullAccessSession();
		expect(s.terminalInputBlocked).toBe(false);
	});

	it('releases as soon as the turn ends', () => {
		const s = fullAccessSession();
		s.isSubmitting = true;
		expect(s.terminalInputBlocked).toBe(true);
		s.isSubmitting = false;
		expect(s.terminalInputBlocked).toBe(false);
	});
});

describe('outgoing prompt shape', () => {
	it("folds an adopted chat thread's handoff note into the system prompt", async () => {
		const s = createShellSession();
		s.adoptChatThread([
			{ role: 'system', content: '[moved here from the Chat tab]' },
			{ role: 'user', content: 'how do I free disk space?' },
			{ role: 'assistant', content: 'run du' }
		]);

		await s.submitShell({
			body: 'do it',
			sessionContext: {} as never,
			currentCwd: '/home',
			recentHistory: []
		});

		const sent = measuredPrompt();
		// Exactly one system message, and it still carries the note: vLLM 400s
		// with "System message must be at the beginning." on two in a row.
		expect(sent.filter((m) => m.role === 'system')).toHaveLength(1);
		expect(sent[0].role).toBe('system');
		expect(sent[0].content).toBe('sys\n\n[moved here from the Chat tab]');
		// The sidebar still renders the note as its own entry.
		expect(s.messages[0].role).toBe('system');
	});
});

describe('AGENTS.md in the Shell assistant', () => {
	const md = {
		files: ['AGENTS.md'],
		text: 'From AGENTS.md:\nRun make check.',
		truncated: false,
		totalBytes: 31
	};
	const submit = (s: ReturnType<typeof createShellSession>) =>
		s.submitShell({
			body: 'run the tests',
			sessionContext: {} as never,
			currentCwd: '/code/repo/src',
			recentHistory: []
		});

	it("carries the trusted repo's instructions and shows them in the sidebar", async () => {
		project.shellProject.mockResolvedValueOnce({ root: '/code/repo', agentsMd: md });
		const s = createShellSession();
		s.fullAccess = true;
		await submit(s);

		expect(project.shellProject).toHaveBeenCalledWith('/code/repo/src');
		expect((await sentToCore()).projectInstructions).toContain('Run make check.');
		expect(s.agentsMd).toEqual(md);
	});

	it('stops using the repo from the badge, for every later turn', async () => {
		project.shellProject.mockResolvedValueOnce({ root: '/code/repo', agentsMd: md });
		const s = createShellSession();
		await submit(s);
		expect(s.projectRoot).toBe('/code/repo');

		s.ignoreProject();
		expect(project.setRepoTrusted).toHaveBeenCalledWith('/code/repo', false);
		expect(s.agentsMd).toBeNull();
		expect(s.projectRoot).toBeNull();
	});

	it('carries them in the troubleshooting assistant too, without project skills', async () => {
		project.shellProject.mockResolvedValueOnce({ root: '/code/repo', agentsMd: md });
		const s = createShellSession();
		s.fullAccess = false;
		await submit(s);

		expect((await sentToCore()).projectInstructions).toContain('Run make check.');
		expect(s.agentsMd).toEqual(md);
		expect(skillsTurn.prepareTurnSkills).toHaveBeenLastCalledWith({
			projectRoot: null,
			codeMode: false
		});
	});
});

describe('Read-only and Full access', () => {
	const submit = (s: ShellSession) =>
		s.submitShell({
			body: 'fix it',
			sessionContext: {} as never,
			currentCwd: '/code/repo',
			recentHistory: []
		});

	it('starts from the Settings → Shell default', () => {
		expect(createShellSession().fullAccess).toBe(false);
	});

	it('Full access runs the Shell code profile with the shell prompt', async () => {
		const s = createShellSession();
		s.fullAccess = true;
		await submit(s);
		const req = await sentToCore();
		expect(req.fullAccess).toBe(true);
		expect(req.content).toBe('fix it');
		expect(req.cwd).toBe('/code/repo');
		// The registry's Shell code profile: the tool set Code mode had.
		expect(hosted.mock.calls.at(-1)![0]).toMatchObject({ fullAccess: true });
		expect(measuredPrompt()[0].content).toBe('full-sys');
	});

	it('Read-only runs the plain shell profile', async () => {
		const s = createShellSession();
		await submit(s);
		expect((await sentToCore()).fullAccess).toBe(false);
		expect(hosted.mock.calls.at(-1)![0]).toMatchObject({ fullAccess: false });
		expect(measuredPrompt()[0].content).toBe('sys');
	});

	it('toggling re-arms "approve for this session"', () => {
		const s = createShellSession();
		approveSession(SHELL_APPROVAL_KEY);
		s.toggleFullAccess();
		expect(s.fullAccess).toBe(true);
		expect(isSessionApproved(SHELL_APPROVAL_KEY)).toBe(false);
	});

	it('saves nothing: no database call after a turn', async () => {
		const s = createShellSession();
		s.fullAccess = true;
		s.bindSession({ sessionId: 7 } as never);
		vi.mocked(invoke).mockClear();
		await submit(s);
		const commands = vi.mocked(invoke).mock.calls.map((c) => c[0]);
		expect(commands.filter((c) => c.startsWith('db_'))).toEqual([]);
	});

	it('a shell moved between windows keeps its mode', () => {
		const s = reattachShellSession(77, 'Shell', true);
		expect(s?.fullAccess).toBe(true);
		const t = reattachShellSession(78, 'Shell');
		expect(t?.fullAccess).toBe(false);
	});
});

describe('Open in Code', () => {
	beforeEach(() => bridge.openCodeAt.mockClear());

	it('opens a Code session at the folder the terminal is in now', async () => {
		const s = createShellSession();
		s.bindSession({ sessionId: 5 } as never);
		vi.mocked(invoke).mockImplementation(
			invokeRouter(
				{ shell_get_context: { current_cwd: '/home/tim/app', completed_total: 0 } },
				undefined
			)
		);
		await s.openInCode();
		expect(bridge.openCodeAt).toHaveBeenCalledWith('/home/tim/app', null);
		// The shell thread stays here.
		expect(s.messages).toEqual([]);
		vi.mocked(invoke).mockReset().mockResolvedValue(undefined);
	});

	it("says so when the shell hasn't reported a folder", async () => {
		const s = createShellSession();
		await expect(s.openInCode()).rejects.toThrow('folder');
		expect(bridge.openCodeAt).not.toHaveBeenCalled();
	});
});

describe('ShellSession mid-turn checkpoints', () => {
	const submit = (s: ShellSession, body: string) =>
		s.submitShell({
			body,
			sessionContext: {} as never,
			currentCwd: '/code/repo',
			recentHistory: []
		});

	it('shows core’s checkpoint, answers it with the user’s choice, and clears it after', async () => {
		const s = createShellSession();
		let decision: unknown = null;
		coreTurn.mockImplementationOnce(async (opts: { sessionId: string }) => {
			decision = await promptSessionCheckpoint(opts.sessionId, {
				kind: 'step_limit',
				stepsTaken: 10,
				stepBudget: 10,
				stepIncrement: 10
			});
			return 'fixed';
		});

		const turn = submit(s, 'why is nginx failing?');
		await vi.waitFor(() => expect(s.checkpoint?.kind).toBe('step_limit'));
		s.resolveCheckpoint({
			action: 'continue',
			steering: { text: 'check journalctl instead', images: [] }
		});
		await turn;

		expect(decision).toEqual({
			action: 'continue',
			steering: { text: 'check journalctl instead', images: [] }
		});
		expect(s.checkpoint).toBeNull();
		// What the user said at the checkpoint stays in the thread, before the answer.
		expect(s.messages.slice(-2)).toEqual([
			{ role: 'user', content: 'check journalctl instead' },
			{ role: 'assistant', content: 'fixed' }
		]);
	});

	/** Core runs `tools`, having written `text` first. */
	function runs(
		opts: { onRound: (r: object) => void; onToolStep: (s: object) => void },
		text: string,
		...tools: string[]
	) {
		opts.onRound({ display: '', text: '', reasoning: '' });
		if (text) opts.onRound({ display: text, text, reasoning: '' });
		for (const id of tools) {
			const step = { stepId: id, toolName: 'shell_read', label: id, detail: null };
			opts.onToolStep({ ...step, status: 'running' });
			opts.onToolStep({ ...step, status: 'done', detail: 'ok' });
		}
	}

	/** Ask at a checkpoint, and answer it with `text`. */
	async function steer(s: ShellSession, sessionId: string, text: string) {
		const decided = promptSessionCheckpoint(sessionId, {
			kind: 'stuck',
			reason: 'repeated_tool',
			detail: 'repeated shell_read 3 times',
			stepsTaken: 3
		});
		s.resolveCheckpoint({ action: 'continue', steering: { text, images: [] } });
		await decided;
	}

	type Core = Parameters<typeof runs>[0] & { sessionId: string };

	it('keeps the thread in the order it happened', async () => {
		const s = createShellSession();
		coreTurn.mockImplementationOnce(async (opts: Core) => {
			runs(opts, 'Reading the log.', 'a', 'b');
			await steer(s, opts.sessionId, 'check journalctl');
			// Already in the thread: what follows comes under it.
			expect(s.messages.at(-1)).toEqual({ role: 'user', content: 'check journalctl' });
			expect(s.searchSteps).toEqual([]);
			runs(opts, 'Reading the journal.', 'c');
			runs(opts, 'Port 80 is taken.');
			return 'Reading the log.Reading the journal.Port 80 is taken.';
		});
		await submit(s, 'why is nginx failing?');

		expect(s.messages).toEqual([
			{ role: 'user', content: 'why is nginx failing?' },
			{ role: 'user', content: 'check journalctl' },
			{ role: 'assistant', content: 'Port 80 is taken.' }
		]);
		const steps = (at: number) => s.messageSteps[at].map((st) => [st.id, st.lead]);
		// The steps have what was written before them. Those before the user's
		// answer stay on the message they followed.
		expect(steps(0)).toEqual([
			['a', 'Reading the log.'],
			['b', undefined]
		]);
		expect(steps(2)).toEqual([['c', 'Reading the journal.']]);
	});

	it('puts steps on what was said after them, when the turn stopped to ask then', async () => {
		const s = createShellSession();
		coreTurn.mockImplementationOnce(async (opts: Core) => {
			runs(opts, '', 'a');
			runs(opts, 'I am stuck.');
			await steer(s, opts.sessionId, 'check journalctl');
			runs(opts, 'Fixed.');
			return 'I am stuck.Fixed.';
		});
		await submit(s, 'why?');
		expect(s.messages.map((m) => m.content)).toEqual([
			'why?',
			'I am stuck.',
			'check journalctl',
			'Fixed.'
		]);
		expect(Object.keys(s.messageSteps)).toEqual(['1']);
	});

	it('keeps what was said and done when the turn then fails', async () => {
		const s = createShellSession();
		coreTurn.mockImplementationOnce(async (opts: Core) => {
			runs(opts, 'Reading the log.', 'a');
			await steer(s, opts.sessionId, 'check journalctl');
			runs(opts, 'Reading the journal.', 'b');
			throw new Error('server went away');
		});
		await submit(s, 'why?');
		expect(s.lastError).toBe('server went away');
		expect(s.messages.map((m) => m.content)).toEqual(['why?', 'check journalctl']);
		expect(s.messageSteps[0]).toMatchObject([{ id: 'a', lead: 'Reading the log.' }]);
		expect(s.messageSteps[1]).toMatchObject([{ id: 'b', lead: 'Reading the journal.' }]);
	});

	it('clears the checkpoint on cancelTurn()', async () => {
		const s = createShellSession();
		coreTurn.mockImplementationOnce(async (opts: { sessionId: string; signal: AbortSignal }) => {
			await promptSessionCheckpoint(
				opts.sessionId,
				{
					kind: 'stuck',
					reason: 'repeated_tool',
					detail: 'repeated run_command 3 times',
					stepsTaken: 3
				},
				opts.signal
			);
			throw new DOMException('Aborted', 'AbortError');
		});

		const turn = submit(s, 'check');
		await vi.waitFor(() => expect(s.checkpoint?.kind).toBe('stuck'));
		s.cancelTurn();
		await turn;

		expect(s.checkpoint).toBeNull();
		expect(s.lastError).toBe('Cancelled.');
	});
});

describe('what a core Shell turn is sent and reports', () => {
	const md = {
		files: ['AGENTS.md'],
		text: 'From AGENTS.md:\nRun make check.',
		truncated: false,
		totalBytes: 31
	};
	const submit = (s: ShellSession) =>
		s.submitShell({
			body: 'run the tests',
			sessionContext: {} as never,
			currentCwd: '/code/repo',
			recentHistory: []
		});

	/** Start the last turn as core would be asked to, and return the request. */
	async function sentToCore(): Promise<Record<string, unknown>> {
		vi.mocked(invoke).mockResolvedValueOnce({ turnId: 't1' });
		const opts = coreTurn.mock.calls.at(-1)![0] as { startTurn: () => Promise<string> };
		await opts.startTurn();
		const call = vi.mocked(invoke).mock.calls.findLast((c) => c[0] === 'shell_send_turn')!;
		return (call[1] as { req: Record<string, unknown> }).req;
	}

	/** Have core report usage and how the turn ended, then answer. */
	function coreEnds(stopReason: string | null) {
		coreTurn.mockImplementationOnce(
			async (opts: {
				onUsage: (u: object) => void;
				onComplete: (reason: string | null) => void;
			}) => {
				await new Promise((r) => setTimeout(r, 5));
				opts.onUsage({ promptTokens: 900, completionTokens: 40, totalTokens: 940 });
				opts.onComplete(stopReason);
				return 'answer';
			}
		);
	}

	it("sends the Think toggle and the trusted repo's instructions", async () => {
		project.shellProject.mockResolvedValueOnce({ root: '/code/repo', agentsMd: md });
		const s = createShellSession();
		s.thinkingEnabled = false;
		await submit(s);

		const req = await sentToCore();
		expect(req.thinkingEnabled).toBe(false);
		expect(req.projectInstructions).toContain('Run make check.');
	});

	it('tells core a stopped turn was not answered, so the model leaves it', async () => {
		const s = createShellSession();
		coreTurn.mockRejectedValueOnce(new DOMException('Aborted', 'AbortError'));
		await s.submitShell({
			body: 'list the big files',
			sessionContext: {} as never,
			currentCwd: '/code/repo',
			recentHistory: []
		});
		expect(s.lastError).toBe('Cancelled.');

		await submit(s);
		const req = await sentToCore();
		expect(req.content).toBe(`[Note from Haruspex] ${UNANSWERED_NOTICE}\n\nrun the tests`);
		expect(req.history).toEqual([{ role: 'user', content: 'list the big files' }]);

		// Once answered, the next turn carries no note.
		await submit(s);
		expect((await sentToCore()).content).toBe('run the tests');
	});

	it('sends no instructions outside a trusted repo', async () => {
		const s = createShellSession();
		await submit(s);
		expect((await sentToCore()).projectInstructions).toBeNull();
	});

	it('shows the answer’s speed, and no stop when the model finished', async () => {
		coreEnds(null);
		const s = createShellSession();
		await submit(s);

		expect(s.messageStats[1]?.completionTokens).toBe(40);
		expect(s.messageStats[1]?.tokensPerSecond).toBeGreaterThan(0);
		expect(s.messageStops[1]).toBeUndefined();
	});

	it('marks an answer core stopped at the step limit, or early', async () => {
		coreEnds('max_iterations');
		const s = createShellSession();
		await submit(s);
		expect(s.messageStops[1]).toBe('max_iterations');

		coreEnds('stuck: repeated run_command 3 times');
		await submit(s);
		expect(s.messageStops[3]).toBe('forced_stop');
	});

	it('reads AGENTS.md again after a turn wrote it, without asking', async () => {
		coreTurn.mockImplementationOnce(async (opts: { onToolStep: (step: object) => void }) => {
			opts.onToolStep({
				stepId: 's1',
				toolName: 'write_agents_md',
				status: 'done',
				label: 'Saved AGENTS.md',
				detail: null,
				images: null
			});
			return 'Saved it.';
		});
		project.knownShellProject.mockResolvedValueOnce({ root: '/code/repo', agentsMd: md });
		const s = createShellSession();
		await submit(s);

		expect(project.knownShellProject).toHaveBeenCalled();
		expect(s.agentsMd).toEqual(md);
		expect(s.projectRoot).toBe('/code/repo');
	});
});

describe('what later turns are told of the tools a turn ran', () => {
	type Hooks = {
		sessionId: string;
		startTurn: () => Promise<string>;
		onRound: (r: object) => void;
		onToolStep: (s: object) => void;
		onUsage: (u: object) => void;
	};
	const submit = (s: ShellSession, body: string) =>
		s.submitShell({
			body,
			sessionContext: {} as never,
			currentCwd: '/code/repo',
			recentHistory: []
		});
	/** Core counts the turn's tokens, some time after it started. */
	async function counts(opts: Hooks) {
		await new Promise((r) => setTimeout(r, 5));
		opts.onUsage({ promptTokens: 900, completionTokens: 40, totalTokens: 940 });
	}
	const call = (id: string, content = '') => ({
		role: 'assistant',
		content,
		toolCalls: [
			{ id, type: 'function', function: { name: 'shell_read', arguments: `{"q":"${id}"}` } }
		]
	});
	const result = (id: string) => ({ role: 'tool', content: `result of ${id}`, toolCallId: id });
	const said = (role: string, content: string) => ({ role, content });

	let outcome: object | null;
	beforeEach(() => {
		outcome = null;
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				shell_send_turn: { sessionId: 's', turnId: 't1' },
				shell_turn_outcome: () => outcome
			})
		);
	});

	/** Core runs `tools`, having written `text` first. */
	function runs(opts: Hooks, text: string, ...tools: string[]) {
		opts.onRound({ display: '', text: '', reasoning: '' });
		if (text) opts.onRound({ display: text, text, reasoning: '' });
		for (const id of tools) {
			const step = { stepId: id, toolName: 'shell_read', label: id, detail: null };
			opts.onToolStep({ ...step, status: 'running' });
			opts.onToolStep({ ...step, status: 'done', detail: 'ok' });
		}
	}

	/** Ask at a checkpoint, and answer it with `text`. */
	async function steer(s: ShellSession, sessionId: string, text: string) {
		const decided = promptSessionCheckpoint(sessionId, {
			kind: 'stuck',
			reason: 'repeated_tool',
			detail: 'repeated shell_read 3 times',
			stepsTaken: 3
		});
		s.resolveCheckpoint({ action: 'continue', steering: { text, images: [] } });
		await decided;
	}

	/** What core is sent for the next turn. */
	async function nextTurn(s: ShellSession) {
		coreTurn.mockImplementationOnce(async (opts: Hooks) => {
			await opts.startTurn();
			outcome = { turnId: 't1', added: [said('assistant', 'ok')], fromUser: [], finished: true };
			return 'ok';
		});
		await submit(s, 'and now?');
		const sent = vi.mocked(invoke).mock.calls.findLast((c) => c[0] === 'shell_send_turn')!;
		return (sent[1] as { req: { history: object[]; content: string } }).req;
	}

	/** The ids of the steps drawn with each message, by its index. */
	const drawn = (s: ShellSession) =>
		Object.fromEntries(Object.entries(s.messageSteps).map(([at, st]) => [at, st.map((x) => x.id)]));

	/** A turn that ran `id` and answered. */
	function turnRunning(id: string, answer: string) {
		coreTurn.mockImplementationOnce(async (opts: Hooks) => {
			await opts.startTurn();
			runs(opts, '', id);
			runs(opts, answer);
			await counts(opts);
			outcome = {
				turnId: 't1',
				added: [call(id), result(id), said('assistant', answer)],
				fromUser: [],
				finished: true
			};
			return answer;
		});
	}

	it('sends the calls and their results, each where it happened', async () => {
		const s = createShellSession();
		const added = [
			call('a', 'Reading the log.'),
			result('a'),
			call('b'),
			result('b'),
			said('assistant', 'Port 80 is taken.')
		];
		coreTurn.mockImplementationOnce(async (opts: Hooks) => {
			await opts.startTurn();
			runs(opts, 'Reading the log.', 'a');
			runs(opts, '', 'b');
			runs(opts, 'Port 80 is taken.');
			outcome = { turnId: 't1', added, fromUser: [], finished: true };
			return 'Reading the log.Port 80 is taken.';
		});
		await submit(s, 'why is nginx failing?');
		// Drawn once, on the answer.
		expect(drawn(s)).toEqual({ 5: ['a', 'b'] });

		const { history, content } = await nextTurn(s);
		expect(history).toEqual([said('user', 'why is nginx failing?'), ...added]);
		expect(content).toBe('and now?');
	});

	it('keeps the calls before and after a checkpoint reply on their own side of it', async () => {
		const s = createShellSession();
		const added = [
			call('a', 'Reading the log.'),
			result('a'),
			said('user', 'check journalctl'),
			call('b'),
			result('b'),
			// The loop's own prompt to the model, and what it answered.
			said('assistant', 'I will look.'),
			said('user', 'Go on.'),
			call('c'),
			result('c'),
			said('assistant', 'Port 80 is taken.')
		];
		coreTurn.mockImplementationOnce(async (opts: Hooks) => {
			await opts.startTurn();
			runs(opts, 'Reading the log.', 'a');
			await steer(s, opts.sessionId, 'check journalctl');
			runs(opts, '', 'b');
			runs(opts, 'I will look.');
			runs(opts, '', 'c');
			runs(opts, 'Port 80 is taken.');
			await counts(opts);
			outcome = { turnId: 't1', added, fromUser: [2], finished: true };
			return 'Reading the log.I will look.Port 80 is taken.';
		});
		await submit(s, 'why?');
		expect(drawn(s)).toEqual({ 0: ['a'], 8: ['b', 'c'] });
		expect(Object.keys(s.messageStats)).toEqual(['8']);

		const { history } = await nextTurn(s);
		expect(history).toEqual([
			said('user', 'why?'),
			...added.slice(0, 5),
			...added.slice(7, 9),
			said('assistant', 'Port 80 is taken.')
		]);
	});

	it('keeps what a stopped turn ran, with the call it stopped answered as stopped', async () => {
		const s = createShellSession();
		coreTurn.mockImplementationOnce(async (opts: Hooks) => {
			await opts.startTurn();
			runs(opts, '', 'a');
			opts.onToolStep({ stepId: 'b', toolName: 'shell_read', label: 'b', status: 'running' });
			// Core marks the turn over a moment after the window saw it stop.
			const added = [call('a'), result('a'), call('b')];
			outcome = { turnId: 't1', added, fromUser: [], finished: false };
			setTimeout(() => (outcome = { ...outcome, finished: true }), 30);
			throw new DOMException('Aborted', 'AbortError');
		});
		const turn = submit(s, 'list the big files');
		await vi.waitFor(() => expect(s.lastError).toBe('Cancelled.'));
		// Still waiting for core: each step is drawn once already.
		expect(s.isSubmitting).toBe(true);
		expect(s.searchSteps).toEqual([]);
		await turn;
		expect(drawn(s)).toEqual({ 0: ['a', 'b'] });

		const { history, content } = await nextTurn(s);
		expect(history).toEqual([
			said('user', 'list the big files'),
			call('a'),
			result('a'),
			call('b'),
			{ role: 'tool', content: STOPPED_CALL_RESULT, toolCallId: 'b' }
		]);
		expect(content).toContain(UNANSWERED_NOTICE);
	});

	it('keeps the finished calls of a failed turn', async () => {
		const s = createShellSession();
		coreTurn.mockImplementationOnce(async (opts: Hooks) => {
			await opts.startTurn();
			runs(opts, '', 'a', 'b');
			const added = [call('a'), result('a'), call('b')];
			outcome = { turnId: 't1', added, fromUser: [], finished: true };
			throw new Error('server went away');
		});
		await submit(s, 'why?');
		expect(drawn(s)).toEqual({ 0: ['a', 'b'] });
		const { history, content } = await nextTurn(s);
		expect(history).toEqual([said('user', 'why?'), call('a'), result('a')]);
		expect(content).toContain(UNANSWERED_NOTICE);
	});

	it("keeps the answer when core can't say what the turn ran, or tells of another", async () => {
		const s = createShellSession();
		for (const told of [null, { turnId: 'older', added: [call('x')], fromUser: [] }]) {
			coreTurn.mockImplementationOnce(async (opts: Hooks) => {
				await opts.startTurn();
				runs(opts, 'Fixed.');
				outcome = told;
				return 'Fixed.';
			});
			await submit(s, 'why?');
		}
		expect(s.messages.map((m) => m.role)).toEqual(['user', 'assistant', 'user', 'assistant']);
	});

	it('trims by what the log draws, and keeps the steps on their answers', async () => {
		const s = createShellSession();
		for (let i = 0; i < 19; i++) {
			turnRunning(`c${i}`, `a${i}`);
			await submit(s, `q${i}`);
		}
		// 38 drawn, and 38 calls and results that are not.
		expect(s.messages).toHaveLength(76);
		turnRunning('c19', 'a19');
		await submit(s, 'q19');

		// A note, then the last four turns whole.
		expect(String(s.messages[0].content)).toContain('trimmed (32 messages)');
		expect(s.messages.slice(1, 5).map((m) => m.role)).toEqual([
			'user',
			'assistant',
			'tool',
			'assistant'
		]);
		expect(s.messages).toHaveLength(17);
		expect(drawn(s)).toEqual({ 4: ['c16'], 8: ['c17'], 12: ['c18'], 16: ['c19'] });
	});

	it('hands the calls and the steps over to another window', async () => {
		const s = createShellSession();
		turnRunning('a', 'Fixed.');
		await submit(s, 'why?');
		const other = createShellSession();
		other.hydrateChat(s.serializeChat());
		expect(other.messages).toEqual(s.messages);
		expect(drawn(other)).toEqual({ 3: ['a'] });
		expect(other.messageStats[3]).toEqual(s.messageStats[3]);
		expect(other.messageStats[3]?.completionTokens).toBe(40);
	});
});

describe('words said aloud in a conversation', () => {
	type Hooks = {
		sessionId: string;
		startTurn: () => Promise<string>;
		cancelTurn: () => void;
		onRound: (r: object) => void;
		onToolStep: (s: object) => void;
		onSteeringTaken: (count: number) => void;
	};
	const PTY = 7;
	let sent: { sessionId: string; content: string; spoken?: boolean }[];
	let steered: { sessionId: string; message: string }[];
	let takes: boolean;
	let outcome: object | null;

	function bound(): ShellSession {
		const s = createShellSession();
		s.bindSession({
			sessionId: PTY,
			context: {} as never,
			getSelection: () => '',
			restart: async () => {},
			serialize: () => ''
		});
		return s;
	}

	beforeEach(() => {
		sent = [];
		steered = [];
		takes = true;
		outcome = null;
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				shell_get_context: { current_cwd: '/w', completed_total: 0 },
				shell_get_recent_history: [],
				shell_get_recent_commands: [],
				shell_pending_command: null,
				shell_integration_status: { marker_count: 0, completed_commands: 0 },
				shell_send_turn: (args) => {
					sent.push((args as { req: (typeof sent)[0] }).req);
					return { sessionId: '7', turnId: `t${sent.length}` };
				},
				shell_steer_turn: (args) => {
					steered.push(args as (typeof steered)[0]);
					return takes;
				},
				shell_turn_outcome: () => outcome
			})
		);
		// A turn answers at once unless a test holds it.
		coreTurn.mockImplementation(async (opts: Hooks) => {
			await opts.startTurn();
			return 'ok';
		});
	});

	/** A turn that runs until the test ends it. */
	function heldTurn() {
		let hooks!: Hooks;
		let end!: { resolve: (answer: string) => void; reject: (e: unknown) => void };
		coreTurn.mockImplementationOnce(async (opts: Hooks & { signal: AbortSignal }) => {
			hooks = opts;
			const ended = new Promise<string>((resolve, reject) => (end = { resolve, reject }));
			ended.catch(() => {});
			opts.signal.addEventListener('abort', () =>
				end.reject(new DOMException('Aborted', 'AbortError'))
			);
			await opts.startTurn();
			return ended;
		});
		return {
			running: () => vi.waitFor(() => expect(sent.length).toBeGreaterThan(0)),
			hooks: () => hooks,
			answer: (text: string) => end.resolve(text),
			fail: () => end.reject(new Error('server went away'))
		};
	}
	const texts = (s: ShellSession) => s.messages.map((m) => m.content);
	const idle = (s: ShellSession) => vi.waitFor(() => expect(s.isSubmitting).toBe(false));

	it('open a turn whose reply is written to be heard, until a message is typed', async () => {
		const s = bound();
		expect(await s.say('what does this error mean')).toBe(true);
		expect([s.spoken, s.aloud]).toEqual([true, true]);
		expect(sent[0]).toMatchObject({ content: 'what does this error mean', spoken: true });

		expect(await s.submitChatMessage('typed')).toBe(true);
		expect([s.spoken, s.aloud]).toEqual([false, false]);
		expect(sent[1]).not.toHaveProperty('spoken');
	});

	it('are given to the running turn, and go in the thread once, where it took them', async () => {
		const s = bound();
		const turn = heldTurn();
		const asked = s.submitChatMessage('why is nginx failing?');
		await turn.running();
		const step = { stepId: 'a', toolName: 'shell_read', label: 'a', detail: null };
		turn.hooks().onRound({ display: '', text: '', reasoning: '' });
		turn.hooks().onRound({ display: 'Reading.', text: 'Reading.', reasoning: '' });
		turn.hooks().onToolStep({ ...step, status: 'running' });
		turn.hooks().onToolStep({ ...step, status: 'done', detail: 'ok' });

		expect(await s.say(' check journalctl ', true)).toBe(true);
		expect(steered).toEqual([{ sessionId: '7', message: 'check journalctl', interrupts: true }]);
		expect(s.waiting).toEqual(['check journalctl']);
		expect([s.spoken, s.aloud]).toEqual([true, false]);
		expect(texts(s)).toEqual(['why is nginx failing?']);

		turn.hooks().onSteeringTaken(1);
		expect(s.waiting).toEqual([]);
		expect(texts(s)).toEqual(['why is nginx failing?', 'check journalctl']);
		const call = (id: string) => ({
			role: 'assistant',
			content: '',
			toolCalls: [{ id, type: 'function', function: { name: 'shell_read', arguments: '{}' } }]
		});
		outcome = {
			turnId: 't1',
			added: [
				call('a'),
				{ role: 'tool', content: 'log', toolCallId: 'a' },
				{ role: 'user', content: 'check journalctl' },
				{ role: 'assistant', content: 'Port 80 is taken.' }
			],
			fromUser: [2],
			finished: true
		};
		turn.answer('Reading.Port 80 is taken.');
		await asked;
		// The call stays ahead of the words that came after it.
		expect(s.messages.map((m) => m.role)).toEqual([
			'user',
			'assistant',
			'tool',
			'user',
			'assistant'
		]);
		expect(texts(s).filter((t) => t === 'check journalctl')).toHaveLength(1);
		expect(texts(s).at(-1)).toBe('Port 80 is taken.');
		await new Promise((r) => setTimeout(r));
		expect(sent).toHaveLength(1);
	});

	it('are the next message when the turn refused them, or never took them', async () => {
		for (const taken of [false, true]) {
			takes = taken;
			sent = [];
			const s = bound();
			const turn = heldTurn();
			const first = s.say('list the big files');
			await turn.running();
			await s.say('only in home');
			await s.say('and sort them');
			expect(sent).toHaveLength(1);
			turn.answer('Here.');
			await first;
			await vi.waitFor(() => expect(sent).toHaveLength(2));
			await idle(s);
			expect(texts(s)).toEqual([
				'list the big files',
				'Here.',
				'only in home\n\nand sort them',
				'ok'
			]);
			expect(sent[1].spoken).toBe(true);
			expect(s.waiting).toEqual([]);
			expect(s.returned).toEqual([]);
			closeShellSession(s.id);
		}
	});

	it('are sent after a failure, and go back to the box after Stop', async () => {
		for (const stopped of [false, true]) {
			sent = [];
			const s = bound();
			const turn = heldTurn();
			const first = s.say('list the big files');
			await turn.running();
			await s.say('wait');
			if (stopped) s.cancelTurn();
			else turn.fail();
			await first;
			if (!stopped) await vi.waitFor(() => expect(sent).toHaveLength(2));
			await idle(s);
			expect(texts(s)).toEqual(
				stopped ? ['list the big files'] : ['list the big files', 'wait', 'ok']
			);
			expect(s.takeReturned()).toEqual(stopped ? ['wait'] : []);
			expect(s.returned).toEqual([]);
			closeShellSession(s.id);
		}
	});

	it('wait until core has the turn, which refuses words before that', async () => {
		const s = bound();
		let start = () => {};
		coreTurn.mockImplementationOnce(async (opts: Hooks) => {
			await new Promise<void>((r) => (start = r));
			await opts.startTurn();
			opts.onSteeringTaken(1);
			return 'ok';
		});
		const first = s.say('one');
		await vi.waitFor(() => expect(coreTurn).toHaveBeenCalled());
		const second = s.say('two');
		await new Promise((r) => setTimeout(r));
		expect(steered).toEqual([]);
		start();
		expect(await Promise.all([first, second])).toEqual([true, true]);
		expect(steered).toHaveLength(1);
		expect(texts(s)).toEqual(['one', 'two', 'ok']);
	});

	it('both arrive when they come one right after the other', async () => {
		const s = bound();
		expect(await Promise.all([s.say('one'), s.say('two')])).toEqual([true, true]);
		await vi.waitFor(() => expect(texts(s).join()).toContain('two'));
		await idle(s);
		expect(texts(s).join().match(/one/g)).toHaveLength(1);
		expect(texts(s).join().match(/two/g)).toHaveLength(1);
	});

	it('answer a checkpoint, and typed guidance silences the reply', async () => {
		const s = bound();
		const ask = (sessionId: string) =>
			promptSessionCheckpoint(sessionId, {
				kind: 'stuck',
				reason: 'r',
				detail: 'd',
				stepsTaken: 3
			} as never);
		const decisions: unknown[] = [];
		coreTurn.mockImplementationOnce(async (opts: Hooks) => {
			await opts.startTurn();
			decisions.push(await ask(opts.sessionId));
			decisions.push(await ask(opts.sessionId));
			return 'fixed';
		});
		const turn = s.say('why?');
		await vi.waitFor(() => expect(s.checkpoint).not.toBeNull());
		expect(await s.say('check journalctl')).toBe(true);
		expect(steered).toEqual([]);
		await vi.waitFor(() => expect(decisions).toHaveLength(1));
		await vi.waitFor(() => expect(s.checkpoint).not.toBeNull());
		expect(s.spoken).toBe(true);
		s.resolveCheckpoint({ action: 'continue', steering: { text: 'typed', images: [] } });
		expect(s.spoken).toBe(false);
		await turn;
		expect(texts(s)).toEqual(['why?', 'check journalctl', 'typed', 'fixed']);
	});

	it('leave the reply to a finished command spoken, though not written for it', async () => {
		const s = bound();
		await s.say('run the tests');
		await s.submitShell({
			body: 'Your background command finished.',
			sessionContext: {} as never,
			currentCwd: '/w',
			recentHistory: []
		});
		expect([s.spoken, s.aloud]).toEqual([true, false]);
		expect(sent[1]).not.toHaveProperty('spoken');
	});

	it('are not sent without a terminal, and the turn keeps its id when that is restarted', async () => {
		const s = createShellSession();
		expect(s.coreSessionId).toBe(`shell-${s.name}`);
		expect(await s.say('hello')).toBe(false);
		expect(await s.say('  ')).toBe(false);
		expect(s.messages).toEqual([]);

		const other = bound();
		const turn = heldTurn();
		const first = other.say('hello');
		await turn.running();
		other.unbindSession();
		expect(other.coreSessionId).toBe('7');
		turn.answer('hi');
		await first;
		expect(other.coreSessionId).toBe(`shell-${other.name}`);
	});
});
