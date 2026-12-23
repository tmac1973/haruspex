import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { invokeRouter } from '#lib/testing/invoke.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import { loadCodeSession } from '#lib/code/db.ts';
import { encodeCodeSession } from '#lib/code/session.ts';
import { CodeSession } from '#lib/stores/code/state.svelte.ts';
import { MERGED_NOTICE } from '#lib/stores/code/sync.ts';

/** The session as stored, and what the backend does with a save. */
let saved: Record<string, unknown> & { thread: string; updated_at: number };
let turn: number;
/** Runs once, while the next turn does. */
let duringTurn: (() => void) | null;

function threadOf(messages: unknown[]): string {
	return encodeCodeSession({
		messages: messages as never,
		messageSteps: {},
		messageStats: {},
		messageStops: {},
		messageHistorySent: {}
	});
}

const stored = () => JSON.parse(saved.thread).messages as { role: string; content: string }[];
const texts = () => stored().map((m) => m.content);

/** Another page's save of one more turn. */
function saveElsewhere(question: string, answer: string): void {
	saved.thread = threadOf([
		...stored(),
		{ role: 'user', content: question },
		{ role: 'assistant', content: answer }
	]);
	saved.updated_at += 1;
}

beforeEach(() => {
	turn = 0;
	duringTurn = null;
	saved = {
		id: 's1',
		title: 'Fix it',
		root: '/proj',
		wsl_distro: null,
		backend: null,
		reasoning_effort: null,
		thread: threadOf([]),
		created_at: 1,
		updated_at: 1,
		notices_seen_at: 1
	};
	vi.mocked(invoke).mockImplementation(
		invokeRouter({
			code_session_load: () => ({ ...saved }),
			code_session_list: () => [{ ...saved }],
			code_session_save: (a) => {
				if (a!.base != null && a!.base !== saved.updated_at) {
					return { saved: false, updated_at: saved.updated_at };
				}
				saved.thread = a!.thread as string;
				saved.updated_at += 1;
				return { saved: true, updated_at: saved.updated_at };
			},
			code_folder_exists: true,
			code_bg_status: [],
			code_notices_take: { notices: [], now: 1 },
			code_send_turn: () => {
				const turnId = `t${++turn}`;
				duringTurn?.();
				duringTurn = null;
				setTimeout(() =>
					__emitCoreEventForTest({
						type: 'turnComplete',
						session_id: 's1',
						turn_id: turnId
					} as never)
				);
				return { sessionId: 's1', turnId };
			},
			code_turn_outcome: () => ({
				turnId: `t${turn}`,
				added: [{ role: 'assistant', content: `answer ${turn}` }],
				fromUser: [],
				fileChanges: [],
				finished: true,
				undeliveredSteering: []
			}),
			task_list: []
		})
	);
});

describe('a Code session open in two places', () => {
	it('sends and saves the turns the other one saved', async () => {
		const desktop = new CodeSession(await loadCodeSession('s1'));
		const browser = new CodeSession(await loadCodeSession('s1'));
		await browser.send('first');
		await desktop.send('second');
		expect(texts()).toEqual(['first', 'answer 1', 'second', 'answer 2']);
		expect(desktop.messages.map((m) => m.content)).toEqual(texts());
		expect(desktop.contextNotice).toBe(MERGED_NOTICE);
		expect(browser.contextNotice).toBeNull();
		const sent = vi
			.mocked(invoke)
			.mock.calls.filter(([cmd]) => cmd === 'code_send_turn')
			.at(-1);
		expect(JSON.stringify(sent)).toContain('answer 1');
		await desktop.dispose();
		await browser.dispose();
	});

	it('merges a turn saved elsewhere while its own ran', async () => {
		const session = new CodeSession(await loadCodeSession('s1'));
		duringTurn = () => saveElsewhere('theirs', 'their answer');
		await session.send('mine');
		expect(texts()).toEqual(['theirs', 'their answer', 'mine', 'answer 1']);
		expect(session.messages.map((m) => m.content)).toEqual(texts());
		expect(session.contextNotice).toBe(MERGED_NOTICE);
		expect(session.saveError).toBeNull();
		// The next save is based on the merged thread.
		await session.send('again');
		expect(texts()).toEqual(['theirs', 'their answer', 'mine', 'answer 1', 'again', 'answer 2']);
		expect(session.contextNotice).toBeNull();
		await session.dispose();
	});

	it('goes on with the turn when the check before it fails', async () => {
		const session = new CodeSession(await loadCodeSession('s1'));
		const route = vi.mocked(invoke).getMockImplementation()!;
		vi.mocked(invoke).mockImplementation((cmd, args, options) =>
			cmd === 'code_session_list' ? Promise.reject(new Error('offline')) : route(cmd, args, options)
		);
		await session.send('mine');
		expect(texts()).toEqual(['mine', 'answer 1']);
		await session.dispose();
	});

	it('says so when another page never stops saving', async () => {
		const session = new CodeSession(await loadCodeSession('s1'));
		const route = vi.mocked(invoke).getMockImplementation()!;
		vi.mocked(invoke).mockImplementation((cmd, args, options) => {
			if (cmd === 'code_session_save') saved.updated_at += 1;
			return route(cmd, args, options);
		});
		await session.persist();
		expect(session.saveError).toContain('Another window or browser');
		await session.dispose();
	});
});
