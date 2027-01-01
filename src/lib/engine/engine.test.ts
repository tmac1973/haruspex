import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';

// A small in-memory `code_sessions` table and claim map: enough for a
// session to be created, run a turn and save it, as `code.test.ts` does.
const db = vi.hoisted(() => {
	const rows = new Map<string, Record<string, unknown>>();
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
		reset() {
			rows.clear();
			n = 0;
		},
		handle(cmd: string, args: Record<string, unknown> = {}): unknown {
			switch (cmd) {
				case 'code_session_create': {
					n += 1;
					const row = {
						id: `s${n}`,
						title: '',
						root: args.root,
						wsl_distro: args.wslDistro ?? null,
						backend: null,
						reasoning_effort: null,
						thread: emptyThread,
						forked_from: null,
						forked_at: null,
						created_at: n,
						updated_at: n
					};
					rows.set(row.id, row);
					return { ...row };
				}
				case 'code_session_save': {
					const row = rows.get(args.id as string)!;
					row.thread = args.thread;
					row.updated_at = (row.updated_at as number) + 1;
					return { saved: true, updated_at: row.updated_at };
				}
				case 'code_session_list':
					return [...rows.values()].map((r) => ({
						id: r.id,
						title: r.title,
						root: r.root,
						wsl_distro: r.wsl_distro,
						updated_at: r.updated_at,
						forked_from: null,
						read_only: false,
						worktree: null
					}));
				case 'code_session_claim':
					return { owner: null, handoff: null };
				case 'code_bg_status':
					return [];
				case 'code_folder_exists':
					return true;
				case 'code_notices_take':
					return { notices: [], now: 1 };
				case 'fs_read_text_full':
					if (args.relPath === 'big.txt') return 'x'.repeat(1_000_005);
					return `contents of ${args.relPath} in ${args.workdir}`;
				case 'code_steer_turn':
					return true;
				case 'code_wsl_distros':
					return ['Ubuntu-24.04'];
				default:
					return undefined;
			}
		}
	};
});

const mocks = vi.hoisted(() => ({
	withInferenceSlot: vi.fn()
}));

// Every command goes to the stand-in database.
vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore(
		{},
		(cmd: string, args?: Record<string, unknown>) => db.handle(cmd, args)
	)
);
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
	resolveBackendDescriptor: () => ({ contextSize: 8192 })
}));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: {
			codeMaxIterations: 40,
			codeAutoApprove: false,
			maxResponseTokensFileWrite: 8192,
			codeRunCommandTimeoutSecs: 30,
			imageModels: [],
			customSystemPrompt: ''
		}
	})
);
vi.mock('#lib/debugLog.ts', async (importOriginal) =>
	(await import('#lib/testing/debugLog.ts')).mockDebugLog(importOriginal)
);

import { invoke } from '@tauri-apps/api/core';
import { flushSync } from 'svelte';
import { closeSession, getOpenSessions, newSession } from '#lib/stores/code.svelte.ts';
import { askCommandApproval } from '#lib/stores/codeCommandApproval.svelte.ts';
import { askUserQuestion } from '#lib/stores/userQuestion.svelte.ts';
import { askApproval } from '#lib/stores/sandboxApproval.svelte.ts';
import { askMemoryApproval } from '#lib/stores/memoryApproval.svelte.ts';
import { askMcpApproval } from '#lib/stores/mcpApproval.svelte.ts';
import { askRepoTrust } from '#lib/stores/repoTrust.svelte.ts';
import { askSkillApproval } from '#lib/stores/skillApproval.svelte.ts';
import { askScreenCapture } from '#lib/stores/screenCaptureApproval.svelte.ts';
import { askCameraUse } from '#lib/stores/cameraApproval.svelte.ts';
import { askFileConflict, resolveConflict } from '#lib/stores/fileConflict.svelte.ts';
import { dispatch, setResync } from './dispatch.ts';
import { emptyMirror, reduce, type Mirror } from './reduce.ts';
import { answerPrompt, currentPrompts, needsScreen, watchPrompts } from './prompts.svelte.ts';
import { sessionState } from './state.ts';
import type { PromptEvent, SessionEvent } from './types.ts';
import { LIVE_MS, watchOpenSessions, watchSession } from './watch.svelte.ts';
import { invokeCalls } from '#lib/testing/invoke.ts';
import { runLiveCoreCodeTurn } from '#lib/stores/code/coreDriver.ts';
import {
	answer,
	answers,
	call,
	failed,
	heldTurn,
	scripted,
	step,
	toolResult
} from '#lib/testing/coreCode.ts';

const turns = vi.mocked(runLiveCoreCodeTurn);

/** Stop points a scripted turn waits at, so a test can look mid-turn. */
function gates() {
	let arrived!: () => void;
	let arrival = new Promise<void>((r) => (arrived = r));
	let resume!: () => void;
	return {
		/** In the turn: say we are here, then wait for `go`. */
		async pause() {
			const wait = new Promise<void>((r) => (resume = r));
			arrived();
			await wait;
		},
		/** In the test: wait until the turn pauses. */
		async reached() {
			await arrival;
			arrival = new Promise<void>((r) => (arrived = r));
		},
		go: () => resume()
	};
}

/** Let effects run and the coalesced live text go out. */
async function settle() {
	flushSync();
	// The clock is fake (below): move it past the coalescing window, no sleep.
	await vi.advanceTimersByTimeAsync(LIVE_MS * 2);
	flushSync();
}

beforeEach(() => {
	vi.useFakeTimers();
});

afterEach(() => {
	vi.useRealTimers();
});

function mirrorOf(events: SessionEvent[]): Mirror {
	return events.reduce(reduce, emptyMirror());
}

beforeEach(async () => {
	for (const s of [...getOpenSessions()]) await closeSession(s.id);
	db.reset();
	vi.mocked(invoke).mockReset();
	turns.mockReset().mockImplementation(answers('ok'));
	mocks.withInferenceSlot
		.mockReset()
		.mockImplementation(async (o: { onAdmitted?: () => void }, fn: () => Promise<unknown>) => {
			o.onAdmitted?.();
			return fn();
		});
});

describe('the events a session sends', () => {
	let events: SessionEvent[];
	let stop: () => void;

	beforeEach(() => {
		events = [];
	});
	afterEach(() => stop?.());

	/** The events, replayed, give exactly what the store holds. */
	async function agree(s: Awaited<ReturnType<typeof newSession>>) {
		await settle();
		const m = mirrorOf(events);
		expect(m.resync).toBe(false);
		expect(m.state).toEqual(sessionState(s));
	}

	it('rebuild the session mid-stream, mid-tool, with steering, and once saved', async () => {
		const s = await newSession('/proj');
		stop = watchSession(s, (e) => events.push(e)).stop;
		const g = gates();
		turns.mockImplementationOnce(
			scripted(async (t) => {
				t.stream('Looking at the loop');
				await g.pause();
				t.step({ ...step('e1', 'fs_edit_text'), status: 'running' });
				await g.pause();
				t.step(step('e1', 'fs_edit_text', 'Edited stats.js'));
				return answer('Fixed the off-by-one.', {
					added: [
						call('e1', 'fs_edit_text', { path: 'stats.js' }),
						toolResult('e1', 'Edited stats.js')
					]
				});
			})
		);

		const sending = s.send('fix the average');
		await g.reached();
		await agree(s);
		expect(s.streamingContent).toContain('Looking');

		await s.send('also add a test');
		expect(invokeCalls(vi.mocked(invoke), 'code_steer_turn')).toEqual([
			{ sessionId: s.id, message: 'also add a test', images: null }
		]);
		g.go();
		await g.reached();
		await agree(s);
		expect(s.searchSteps).toHaveLength(1);

		g.go();
		await sending;
		await agree(s);
		expect(s.status).toBe('idle');
		expect(s.messages.at(-1)?.content).toContain('Fixed the off-by-one.');
	});

	it('rebuild a stopped turn', async () => {
		const s = await newSession('/proj');
		stop = watchSession(s, (e) => events.push(e)).stop;
		const turn = heldTurn({ before: (t) => t.stream('Starting') });
		turns.mockImplementationOnce(turn.impl);
		const sending = s.send('refactor it');
		await turn.running;
		s.stop();
		await sending;
		await agree(s);
		expect(s.lastError).toBe('Stopped.');
	});

	it('rebuild a turn that failed', async () => {
		const s = await newSession('/proj');
		stop = watchSession(s, (e) => events.push(e)).stop;
		turns.mockImplementationOnce(scripted(() => failed('the server went away')));
		await s.send('hello');
		await agree(s);
		expect(s.lastError).toContain('the server went away');
	});

	it('number each session from one, starting with a snapshot', async () => {
		const s = await newSession('/proj');
		stop = watchSession(s, (e) => events.push(e)).stop;
		await s.send('hi');
		await settle();
		expect(events[0].type).toBe('snapshot');
		expect(events.map((e) => e.seq)).toEqual(events.map((_, i) => i + 1));
	});

	it('say a closed session is closed', async () => {
		events = [];
		const watch = watchOpenSessions((e) => events.push(e as SessionEvent));
		stop = watch.stop;
		const s = await newSession('/proj');
		await settle();
		expect(events.some((e) => e.sessionId === s.id && e.type === 'snapshot')).toBe(true);
		await closeSession(s.id);
		await settle();
		expect(events.at(-1)).toMatchObject({ sessionId: s.id, type: 'closed' });
		expect(mirrorOf(events.filter((e) => e.sessionId === s.id)).closed).toBe(true);
	});
});

describe('the mirror', () => {
	const snap = (seq: number) =>
		({
			seq,
			sessionId: 's',
			type: 'snapshot',
			state: { status: 'idle' }
		}) as unknown as SessionEvent;

	it('asks for a resync on a gap, and keeps what it had', () => {
		let m = reduce(emptyMirror(), snap(1));
		const before = m.state;
		m = reduce(m, { seq: 3, sessionId: 's', type: 'status', status: 'running', busy: true });
		expect(m.resync).toBe(true);
		expect(m.state).toBe(before);
	});

	it('asks for a resync on an event before any snapshot', () => {
		const m = reduce(emptyMirror(), {
			seq: 4,
			sessionId: 's',
			type: 'live',
			streamingContent: 'x',
			roundText: ''
		});
		expect(m).toMatchObject({ state: null, resync: true });
	});

	it('takes a snapshot whatever came before', () => {
		let m = reduce(emptyMirror(), snap(1));
		m = reduce(m, { seq: 9, sessionId: 's', type: 'status', status: 'running', busy: true });
		m = reduce(m, snap(10));
		expect(m).toMatchObject({ resync: false, seq: 10 });
	});
});

describe('prompts', () => {
	it('carry the asking session, and answer only the one showing', async () => {
		const first = askCommandApproval({
			command: 'rm -rf a',
			reasons: [],
			requester: 'Code · A',
			sessionId: 's1'
		});
		const second = askCommandApproval({
			command: 'rm -rf b',
			reasons: [],
			requester: 'Code · B',
			sessionId: 's2'
		});
		const [p1] = currentPrompts('main');
		expect(p1).toMatchObject({ kind: 'command', sessionId: 's1', detail: { queued: 1 } });

		await answerPrompt('main', p1.promptId, { kind: 'command', choice: 'deny' });
		expect(await first).toBe('deny');
		// A second screen answering the prompt it saw: that one is gone.
		await expect(
			answerPrompt('main', p1.promptId, { kind: 'command', choice: 'deny' })
		).rejects.toThrow('not showing');
		const [p2] = currentPrompts('main');
		expect(p2).toMatchObject({ sessionId: 's2' });
		expect(p2.promptId).not.toBe(p1.promptId);
		await answerPrompt('main', p2.promptId, { kind: 'command', choice: 'allow_once' });
		expect(await second).toBe('allow_once');
	});

	it('answers a question with the answer it was given', async () => {
		const asked = askUserQuestion({
			question: 'Which file?',
			options: [{ label: 'a.ts' }, { label: 'b.ts' }],
			sessionId: 's1'
		});
		const [p] = currentPrompts('main');
		expect(p).toMatchObject({ kind: 'question', sessionId: 's1', answerable: true });
		await expect(
			answerPrompt('main', p.promptId, { kind: 'command', choice: 'deny' })
		).rejects.toThrow('question prompt');
		await answerPrompt('main', p.promptId, {
			kind: 'question',
			answer: { kind: 'selected', labels: ['b.ts'] }
		});
		expect(await asked).toEqual({ kind: 'selected', labels: ['b.ts'] });
	});

	it('lists and answers the sandbox and memory prompts a chat raises', async () => {
		const run = askApproval({ code: 'print(1)', mode: 'once-per-chat', chatId: 'c1' });
		const [p] = currentPrompts('main');
		expect(p).toMatchObject({
			kind: 'sandbox',
			chatId: 'c1',
			answerable: true,
			detail: { code: 'print(1)' }
		});
		await expect(
			answerPrompt('main', p.promptId, { kind: 'memory', choice: 'deny' })
		).rejects.toThrow('sandbox prompt');
		await answerPrompt('main', p.promptId, { kind: 'sandbox', choice: 'allow_chat' });
		expect(await run).toBe('allow_chat');

		const remember = askMemoryApproval({
			content: 'Likes tabs',
			category: 'preference' as never,
			chatId: 'c1'
		});
		const [m] = currentPrompts('main');
		expect(m).toMatchObject({ kind: 'memory', detail: { content: 'Likes tabs' } });
		await answerPrompt('main', m.promptId, { kind: 'memory', choice: 'deny' });
		expect(await remember).toBe('deny');
	});

	it('answers an MCP approval and the repo-trust question', async () => {
		const run = askMcpApproval({
			serverId: 'gh',
			serverLabel: 'GitHub',
			toolName: 'create_issue',
			description: 'Opens an issue',
			annotations: null,
			args: { title: 'Bug' }
		});
		const [p] = currentPrompts('main');
		expect(p).toMatchObject({
			kind: 'mcp',
			answerable: true,
			detail: { server: 'GitHub', tool: 'create_issue', args: { title: 'Bug' } }
		});
		await answerPrompt('main', p.promptId, { kind: 'mcp', choice: 'allow_always' });
		expect(await run).toBe('allow_always');

		const trusted = askRepoTrust({ root: '/src/app', skills: 2, agentsMd: true });
		const [t] = currentPrompts('main');
		expect(t).toMatchObject({ kind: 'repo-trust', detail: { skills: 2, agentsMd: true } });
		await answerPrompt('main', t.promptId, { kind: 'repo-trust', trust: false });
		expect(await trusted).toBe(false);
	});

	it("answers the assistant's screenshot prompt, in the chat that asked", async () => {
		const shot = askScreenCapture({ target: 'window', chatId: 'c1', sessionId: null });
		const [p] = currentPrompts('main');
		expect(p).toMatchObject({
			kind: 'screen-capture',
			chatId: 'c1',
			answerable: true,
			detail: { target: 'window' }
		});
		await answerPrompt('main', p.promptId, { kind: 'screen-capture', choice: 'allow' });
		expect(await shot).toBe('allow');
	});

	it("answers the assistant's camera prompt, in the chat that asked", async () => {
		const use = askCameraUse({ cameras: ['Kitchen'], action: 'listen', chatId: 'c1' });
		const [p] = currentPrompts('main');
		expect(p).toMatchObject({
			kind: 'camera',
			chatId: 'c1',
			answerable: true,
			detail: { cameras: ['Kitchen'], action: 'listen' }
		});
		await answerPrompt('main', p.promptId, { kind: 'camera', choice: 'deny' });
		expect(await use).toBe('deny');
	});

	it('leaves out what a browser’s turn asks here: core has sent it to the browsers', async () => {
		const gone = new AbortController();
		const origin = { peerId: 'remote-control', name: 'Remote control' };
		const use = askCameraUse(
			{ cameras: ['Kitchen'], action: 'listen', chatId: 'c1', origin },
			gone.signal
		);
		expect(currentPrompts('main')).toEqual([]);
		gone.abort();
		expect(await use).toBe('deny');
	});

	it('answers the file-exists question, in the chat that asked', async () => {
		const write = askFileConflict('report.docx', 'c1');
		const [p] = currentPrompts('main');
		expect(p).toMatchObject({
			kind: 'file-conflict',
			sessionId: null,
			chatId: 'c1',
			answerable: true,
			detail: { path: 'report.docx', choices: ['overwrite', 'counter', 'cancel'] }
		});
		await expect(
			answerPrompt('main', p.promptId, { kind: 'file-conflict', choice: 'yes' as never })
		).rejects.toThrow('overwrite, counter or cancel');
		await answerPrompt('main', p.promptId, { kind: 'file-conflict', choice: 'counter' });
		expect(await write).toBe('counter');
		expect(currentPrompts('main')).toEqual([]);
	});

	it('clears the file-exists prompt when the desktop answers it', async () => {
		const events: PromptEvent[] = [];
		const stop = watchPrompts('main', (e) => events.push(e));
		const write = askFileConflict('notes.md');
		flushSync();
		const shown = events.find((e) => e.type === 'prompt');
		expect(shown).toMatchObject({ prompt: { kind: 'file-conflict', chatId: null } });
		const id = shown?.type === 'prompt' ? shown.prompt.promptId : '';
		resolveConflict('overwrite');
		flushSync();
		expect(await write).toBe('overwrite');
		expect(events.at(-1)).toMatchObject({ type: 'prompt-cleared', promptId: id });
		await expect(
			answerPrompt('main', id, { kind: 'file-conflict', choice: 'cancel' })
		).rejects.toThrow('is not showing');
		stop();
	});

	it('saves a skill as edited, or rejects it, and keeps it when saving fails', async () => {
		const save = vi.fn(async (text: string) => {
			if (text === 'bad') throw new Error('disk full');
		});
		const request = {
			kind: 'skill' as const,
			update: false,
			name: 'release',
			dir: '/skills/release',
			project: false,
			text: 'v1',
			current: null,
			save
		};
		const saved = askSkillApproval(request);
		const [p] = currentPrompts('main');
		expect(p).toMatchObject({ kind: 'skill', detail: { name: 'release', text: 'v1' } });
		await expect(
			answerPrompt('main', p.promptId, { kind: 'skill', action: 'save', text: 'bad' })
		).rejects.toThrow('disk full');
		expect(currentPrompts('main')[0]?.promptId).toBe(p.promptId);
		await answerPrompt('main', p.promptId, { kind: 'skill', action: 'save', text: 'v2' });
		expect(save).toHaveBeenLastCalledWith('v2');
		expect(await saved).toEqual({ kind: 'saved', edited: true });

		const rejected = askSkillApproval({ ...request, save: vi.fn() });
		const [r] = currentPrompts('main');
		await answerPrompt('main', r.promptId, { kind: 'skill', action: 'reject', reason: 'not now' });
		expect(await rejected).toEqual({ kind: 'rejected', reason: 'not now' });
	});

	it('say which session waits, and that one needs the screen when they cannot', async () => {
		const mcp = { serverId: 'gh', serverLabel: 'GitHub', toolName: 'x', description: null };
		const ask = (sessionId?: string) =>
			askMcpApproval({ ...mcp, annotations: null, args: {}, sessionId });
		const asked = [ask('s1'), ask('s2'), ask()];
		const needs = () => ['s1', 's2', 's3'].map((s) => needsScreen('main', s));
		const deny = async () => {
			const [p] = currentPrompts('main');
			await answerPrompt('main', p.promptId, { kind: 'mcp', choice: 'deny' });
			return p.sessionId;
		};
		// The second waits behind the first.
		expect(needs()).toEqual([false, true, false]);
		expect(await deny()).toBe('s1');
		expect(needs()).toEqual([false, false, false]);
		expect(await deny()).toBe('s2');
		// Nobody can tell whose this one is.
		expect(needs()).toEqual([true, true, true]);
		expect(await deny()).toBeNull();
		expect(needs()).toEqual([false, false, false]);
		await Promise.all(asked);
	});

	it('send an event as a prompt shows and as it goes', async () => {
		const events: PromptEvent[] = [];
		const stop = watchPrompts('main', (e) => events.push(e));
		const asked = askCommandApproval({ command: 'rm x', reasons: [], sessionId: 's1' });
		flushSync();
		const [p] = currentPrompts('main');
		await answerPrompt('main', p.promptId, { kind: 'command', choice: 'deny' });
		await asked;
		flushSync();
		stop();
		expect(events.map((e) => e.type)).toEqual(['prompt', 'prompt-cleared']);
		expect(events[0]).toMatchObject({ sessionId: 's1', seq: 1 });
	});
});

describe('operations', () => {
	it('send to a session, or steer it while it runs', async () => {
		const s = await newSession('/proj');
		const turn = heldTurn();
		turns.mockImplementationOnce(turn.impl);
		expect(await dispatch({ type: 'session.send', id: s.id, text: 'go' }, 'main')).toEqual({
			started: true
		});
		await turn.running;
		expect(await dispatch({ type: 'session.send', id: s.id, text: 'and this' }, 'main')).toEqual({
			steered: true
		});
		expect(invokeCalls(vi.mocked(invoke), 'code_steer_turn')).toEqual([
			{ sessionId: s.id, message: 'and this', images: null }
		]);
		turn.finish();
		await vi.waitFor(() => expect(s.status).toBe('idle'));
	});

	it("a turn sent from the page can't hand a command to this computer's Shell", async () => {
		const s = await newSession('/proj');
		const seen: boolean[] = [];
		turns.mockImplementation(scripted((t) => void seen.push(t.host.remote)));
		await dispatch({ type: 'session.send', id: s.id, text: 'from the page' }, 'main');
		await vi.waitFor(() => expect(s.status).toBe('idle'));
		await s.send('from the desktop');
		expect(seen).toEqual([true, false]);
	});

	it('compact a session, saying when there is nothing to summarise or it is busy', async () => {
		const s = await newSession('/proj');
		const compactNow = vi.fn(async () => 'compacted' as const);
		s.compactNow = compactNow;
		// Two short turns: everything fits in what is kept whole.
		s.messages = [
			{ role: 'user', content: 'a' },
			{ role: 'assistant', content: 'b' }
		];
		expect(await dispatch({ type: 'session.compact', id: s.id }, 'main')).toEqual({
			started: false,
			reason: 'nothing to summarise yet'
		});
		// Turns well past a quarter of the 8K window.
		s.messages = Array.from({ length: 8 }, (_, i) => ({
			role: i % 2 === 0 ? ('user' as const) : ('assistant' as const),
			content: 'x'.repeat(4000)
		}));
		expect(
			await dispatch({ type: 'session.compact', id: s.id, instructions: 'keep X' }, 'main')
		).toEqual({ started: true });
		expect(compactNow).toHaveBeenCalledWith('keep X');

		s.status = 'running';
		await expect(dispatch({ type: 'session.compact', id: s.id }, 'main')).rejects.toThrow('busy');
		s.status = 'idle';
	});

	it('report the compaction and summarising in the session state', async () => {
		const s = await newSession('/proj');
		expect(sessionState(s)).toMatchObject({ compaction: null, compacting: false });
		s.compaction = { at: 2, summary: 'Earlier.', summarizedAt: 1 };
		s.compacting = true;
		expect(sessionState(s)).toMatchObject({
			compaction: { at: 2, summary: 'Earlier.' },
			compacting: true
		});
	});

	it('read a file in the session folder, and nothing outside it', async () => {
		const s = await newSession('/proj');
		expect(
			await dispatch({ type: 'session.readFile', id: s.id, path: 'src/a.ts' }, 'main')
		).toEqual({ path: 'src/a.ts', content: 'contents of src/a.ts in /proj', truncated: false });
		// An absolute path inside the folder is taken relative to it.
		const abs = (await dispatch(
			{ type: 'session.readFile', id: s.id, path: '/proj/b.ts' },
			'main'
		)) as { path: string };
		expect(abs.path).toBe('b.ts');
		await expect(
			dispatch({ type: 'session.readFile', id: s.id, path: '../etc/passwd' }, 'main')
		).rejects.toThrow('outside');
		const big = (await dispatch(
			{ type: 'session.readFile', id: s.id, path: 'big.txt' },
			'main'
		)) as { content: string; truncated: boolean };
		expect(big.truncated).toBe(true);
		expect(big.content).toHaveLength(1_000_000);
	});

	it('refuse a session that is not open here', async () => {
		await expect(dispatch({ type: 'session.get', id: 'nope' }, 'main')).rejects.toThrow('not open');
	});

	it('list open sessions with their status, and saved ones without', async () => {
		const a = await newSession('/a');
		const b = await newSession('/b');
		await closeSession(b.id);
		const list = await dispatch({ type: 'sessions.list' }, 'main');
		expect(list).toEqual([
			{
				id: a.id,
				title: '',
				root: '/a',
				wslDistro: null,
				status: 'idle',
				window: 'main',
				updatedAt: expect.any(Number)
			},
			{
				id: b.id,
				title: '',
				root: '/b',
				wslDistro: null,
				status: null,
				window: null,
				updatedAt: expect.any(Number)
			}
		]);
	});

	it('make a session in a WSL distro, and say which distros there are', async () => {
		expect(await dispatch({ type: 'wsl.distros' }, 'main')).toEqual(['Ubuntu-24.04']);
		const made = (await dispatch(
			{ type: 'session.new', root: '/home/tim/p', wslDistro: 'Ubuntu-24.04' },
			'main'
		)) as { id: string; wslDistro: string | null };
		expect(made.wslDistro).toBe('Ubuntu-24.04');
		const state = (await dispatch({ type: 'session.get', id: made.id }, 'main')) as {
			wslDistro: string | null;
		};
		expect(state.wslDistro).toBe('Ubuntu-24.04');
		const list = (await dispatch({ type: 'sessions.list' }, 'main')) as {
			id: string;
			wslDistro: string | null;
		}[];
		expect(list.find((s) => s.id === made.id)?.wslDistro).toBe('Ubuntu-24.04');
	});

	it('resync sends a fresh snapshot', async () => {
		const events: SessionEvent[] = [];
		const watch = watchOpenSessions((e) => events.push(e as SessionEvent));
		setResync(watch.resync);
		const s = await newSession('/proj');
		await settle();
		const before = events.length;
		await dispatch({ type: 'session.resync', id: s.id }, 'main');
		expect(events.slice(before)).toMatchObject([{ type: 'snapshot', sessionId: s.id }]);
		watch.stop();
	});
});
