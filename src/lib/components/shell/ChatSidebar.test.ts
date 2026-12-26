// The assistant's log reads in the order things happened: what it wrote, the
// tools that followed, what the user answered, and what came after that.
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { invokeRouter } from '#lib/testing/invoke.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import { promptSessionCheckpoint } from '#lib/agent/checkpointGate.ts';
import { ShellSession } from '#lib/stores/shell.svelte.ts';
import ChatSidebar from './ChatSidebar.svelte';

vi.mock('#lib/shell/hostedTurn.ts', () => ({
	startShellHostedTurn: () => ({ desktop: null, end: () => {} })
}));
vi.mock('#lib/skills/project.ts', () => ({
	shellProject: async () => ({ root: null, agentsMd: null }),
	knownShellProject: async () => ({ root: null, agentsMd: null }),
	setRepoTrusted: () => {}
}));

/** The core session of a tab with no terminal, as the store names it. */
const SESSION = 'shell-Shell 1';
let turns: number;

beforeEach(() => {
	turns = 0;
	vi.mocked(invoke).mockReset();
	vi.mocked(invoke).mockImplementation(
		invokeRouter({
			shell_send_turn: () => ({ sessionId: SESSION, turnId: `t${++turns}` }),
			shell_steer_turn: true
		})
	);
});

const emit = (event: object) =>
	__emitCoreEventForTest({ session_id: SESSION, turn_id: `t${turns}`, ...event } as CoreEvent);

/** One model call: what it writes, then the tools it runs. */
function round(text: string, ...tools: string[]) {
	emit({ type: 'toolRoundStart', round: 1 });
	if (text) emit({ type: 'tokenDelta', delta: text, provisional: false });
	for (const label of tools) {
		const step = { type: 'toolStep', step_id: label, tool_name: 'run_command', label };
		emit({ ...step, status: 'running' });
		emit({ ...step, status: 'done', detail: 'ok' });
	}
}

function open() {
	const session = new ShellSession('s1', 'Shell 1');
	session.sidebarOpen = true;
	const { container } = render(ChatSidebar, { session });
	/** Which of `parts` the log shows, in the order it shows them. */
	const order = (...parts: string[]) => {
		const text = container.querySelector('.thread')?.textContent ?? '';
		return parts.filter((p) => text.includes(p)).sort((a, b) => text.indexOf(a) - text.indexOf(b));
	};
	/** Send `body`, and wait until core has the turn. */
	const ask = async (body: string) => {
		const before = turns;
		const done = session.submitShell({
			body,
			sessionContext: {} as never,
			currentCwd: '/',
			recentHistory: []
		});
		await waitFor(() => expect(turns).toBe(before + 1));
		await Promise.resolve();
		return done;
	};
	return { session, order, ask };
}

describe('the order of the assistant log', () => {
	it('puts a later turn under the answer before it', async () => {
		const { session, order, ask } = open();
		const log = ['Q-ONE', 'TOOL-A', 'ANSWER-ONE', 'Q-TWO', 'TOOL-B', 'ANSWER-TWO'];

		void ask('Q-ONE');
		await waitFor(() => expect(turns).toBe(1));
		round('', 'TOOL-A');
		round('ANSWER-ONE');
		emit({ type: 'turnComplete' });
		await waitFor(() => expect(session.isSubmitting).toBe(false));

		void ask('Q-TWO');
		await waitFor(() => expect(turns).toBe(2));
		round('', 'TOOL-B');
		await waitFor(() => expect(order(...log)).toEqual(log.slice(0, 5)));
		round('ANSWER-TWO');
		emit({ type: 'turnComplete' });
		await waitFor(() => expect(session.isSubmitting).toBe(false));
		expect(order(...log)).toEqual(log);
	});

	it('keeps what the assistant wrote above the tools it ran next', async () => {
		const { session, order, ask } = open();
		const log = ['QUESTION', 'TOOL-A', 'REMARK', 'TOOL-B', 'TOOL-C', 'ANSWER'];

		void ask('QUESTION');
		await waitFor(() => expect(turns).toBe(1));
		round('', 'TOOL-A');
		round('REMARK', 'TOOL-B');
		await waitFor(() => expect(order(...log)).toEqual(log.slice(0, 4)));
		round('', 'TOOL-C');
		await waitFor(() => expect(order(...log)).toEqual(log.slice(0, 5)));
		round('ANSWER');
		emit({ type: 'turnComplete' });
		await waitFor(() => expect(session.isSubmitting).toBe(false));
		await waitFor(() => expect(order(...log)).toEqual(log));
	});

	it('puts what the user answered at a checkpoint between the steps around it', async () => {
		const { session, order, ask } = open();
		const log = ['QUESTION', 'REMARK', 'TOOL-A', 'STEER', 'TOOL-B', 'ANSWER'];

		void ask('QUESTION');
		await waitFor(() => expect(turns).toBe(1));
		round('REMARK', 'TOOL-A');
		const decided = promptSessionCheckpoint(SESSION, {
			kind: 'stuck',
			reason: 'repeated_tool',
			detail: 'ran it 3 times',
			stepsTaken: 3
		});
		await waitFor(() => expect(session.checkpoint).not.toBeNull());
		session.resolveCheckpoint({ action: 'continue', steering: { text: 'STEER', images: [] } });
		await decided;
		round('', 'TOOL-B');
		await waitFor(() => expect(order(...log)).toEqual(log.slice(0, 5)));
		round('ANSWER');
		emit({ type: 'turnComplete' });
		await waitFor(() => expect(session.isSubmitting).toBe(false));
		await waitFor(() => expect(order(...log)).toEqual(log));
	});
});

describe('what is said aloud during a turn', () => {
	const box = () => screen.getByRole<HTMLTextAreaElement>('textbox');

	it('waits at the end of the log until the turn takes it, and then stays in its place', async () => {
		const { session, order, ask } = open();
		const log = ['QUESTION', 'TOOL-A', 'SAID', 'TOOL-B', 'ANSWER'];
		void ask('QUESTION');
		await waitFor(() => expect(turns).toBe(1));
		round('', 'TOOL-A');
		await session.say('SAID');
		const waiting = () => screen.queryByTitle('Given to the assistant at its next step.');
		await waitFor(() => expect(waiting()?.textContent).toContain('SAID'));

		emit({ type: 'steeringTaken', count: 1 });
		round('', 'TOOL-B');
		await waitFor(() => expect(waiting()).toBeNull());
		round('ANSWER');
		emit({ type: 'turnComplete' });
		await waitFor(() => expect(session.isSubmitting).toBe(false));
		await waitFor(() => expect(order(...log)).toEqual(log));
	});

	it('goes in the box, before what is typed there, when the turn is stopped', async () => {
		const { session, ask } = open();
		void ask('QUESTION');
		await waitFor(() => expect(turns).toBe(1));
		await session.say('SAID');
		await fireEvent.input(box(), { target: { value: 'typed' } });
		session.cancelTurn();
		emit({ type: 'turnError', message: 'cancelled', cancelled: true });
		await waitFor(() => expect(box().value).toBe('SAID\n\ntyped'));
		expect(session.returned).toEqual([]);
	});
});
