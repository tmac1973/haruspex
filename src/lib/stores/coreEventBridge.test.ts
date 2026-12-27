import { beforeEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
	askUserQuestion: vi.fn(),
	askCommandApproval: vi.fn(),
	core_interaction_reply: vi.fn(),
	isTauriRuntime: vi.fn(() => false)
}));

vi.mock('#lib/ipc/transport.ts', () => ({
	isTauriRuntime: mocks.isTauriRuntime
}));

vi.mock('#lib/ipc/rpc.ts', () => ({
	rpc: {
		core_interaction_reply: mocks.core_interaction_reply
	}
}));

vi.mock('#lib/stores/userQuestion.svelte.ts', () => ({
	askUserQuestion: mocks.askUserQuestion
}));

// Only the dialog is faked: the approval router keeps "for this session" in
// the real store.
vi.mock('#lib/stores/codeCommandApproval.svelte.ts', async (original) => ({
	...(await original<typeof import('#lib/stores/codeCommandApproval.svelte.ts')>()),
	askCommandApproval: mocks.askCommandApproval
}));

import {
	__emitCoreEventForTest,
	askOpenPrompts,
	registerCoreEventListener
} from '#lib/stores/coreEventBridge.svelte.ts';
import { getPendingConflict, resolveConflict } from '#lib/stores/fileConflict.svelte.ts';
import { getPendingApproval, resolveApproval } from '#lib/stores/sandboxApproval.svelte.ts';

describe('coreEventBridge browser prompt handlers', () => {
	beforeEach(() => {
		mocks.askUserQuestion.mockReset();
		mocks.askCommandApproval.mockReset();
		mocks.core_interaction_reply.mockReset().mockResolvedValue(true);
		mocks.isTauriRuntime.mockReturnValue(false);
	});

	it('replies with user answer on ask_user promptRequest in browser mode', async () => {
		mocks.askUserQuestion.mockResolvedValueOnce({ kind: 'selected', labels: ['Yes'] });
		const seen: unknown[] = [];
		const unsub = registerCoreEventListener((ev) => seen.push(ev));

		__emitCoreEventForTest(
			{
				type: 'promptRequest',
				session_id: 's1',
				prompt_id: 'p1',
				kind: 'ask_user',
				payload: { question: 'Proceed?', options: ['Yes', 'No'] }
			},
			1
		);
		await vi.waitFor(() => expect(mocks.core_interaction_reply).toHaveBeenCalledTimes(1));
		expect(mocks.askUserQuestion).toHaveBeenCalledWith(
			{ question: 'Proceed?', options: [{ label: 'Yes' }, { label: 'No' }] },
			expect.any(AbortSignal)
		);
		// Core reads the answer as one string: the option, as it offered it.
		expect(mocks.core_interaction_reply).toHaveBeenCalledWith({
			requestId: 'p1',
			ok: true,
			payload: { answer: 'Yes' }
		});
		expect(seen).toHaveLength(1);
		unsub();
	});

	it('asks what a turn it comes to still waits for, once', async () => {
		mocks.askUserQuestion.mockReturnValue(new Promise(() => {}));
		const prompt = (id: string) =>
			({
				type: 'promptRequest',
				session_id: 's1',
				turn_id: 't1',
				prompt_id: id,
				kind: 'ask_user',
				payload: { question: 'Which?' }
			}) as never;
		__emitCoreEventForTest(prompt('shown'));
		__emitCoreEventForTest({
			type: 'promptResolved',
			session_id: 's1',
			prompt_id: 'answered'
		} as never);
		expect(mocks.askUserQuestion).toHaveBeenCalledTimes(1);
		askOpenPrompts([prompt('shown'), prompt('answered'), prompt('new')]);
		expect(mocks.askUserQuestion).toHaveBeenCalledTimes(2);
	});

	it('replies ok:false when ask_user is cancelled/aborted', async () => {
		mocks.askUserQuestion.mockRejectedValueOnce(new DOMException('Aborted', 'AbortError'));
		__emitCoreEventForTest(
			{
				type: 'promptRequest',
				session_id: 's1',
				prompt_id: 'p2',
				kind: 'ask_user',
				payload: { question: 'Continue?', options: [] }
			},
			2
		);
		await vi.waitFor(() => expect(mocks.core_interaction_reply).toHaveBeenCalledTimes(1));
		expect(mocks.core_interaction_reply).toHaveBeenCalledWith({
			requestId: 'p2',
			ok: false,
			payload: null,
			error: expect.stringContaining('Aborted')
		});
	});

	it('asks about a file that exists, and sends core the answer', async () => {
		__emitCoreEventForTest({
			type: 'promptRequest',
			session_id: 'chat-1',
			prompt_id: 'p4',
			kind: 'resolve_file_conflict',
			payload: { session_id: 'chat-1', path: 'notes.md', detail: '' }
		});
		await vi.waitFor(() => expect(getPendingConflict()?.path).toBe('notes.md'));
		resolveConflict('counter');
		await vi.waitFor(() =>
			expect(mocks.core_interaction_reply).toHaveBeenCalledWith({
				requestId: 'p4',
				ok: true,
				payload: 'keepBoth'
			})
		);
	});

	it.each([
		['allow_once', 'approved'],
		['allow_chat', 'approvedForChat']
	] as const)('sends core %s for Python as %s', async (choice, payload) => {
		__emitCoreEventForTest({
			type: 'promptRequest',
			session_id: 'chat-1',
			prompt_id: 'p5',
			kind: 'request_approval',
			payload: {
				session_id: 'chat-1',
				kind: 'sandbox',
				payload: { code: 'print(1)', mode: 'once-per-chat' }
			}
		});
		await vi.waitFor(() => expect(getPendingApproval()?.code).toBe('print(1)'));
		resolveApproval(choice);
		await vi.waitFor(() =>
			expect(mocks.core_interaction_reply).toHaveBeenCalledWith({
				requestId: 'p5',
				ok: true,
				payload
			})
		);
	});

	it('maps request_approval allow/deny choices to core_interaction_reply', async () => {
		mocks.askCommandApproval.mockResolvedValueOnce('deny');
		__emitCoreEventForTest(
			{
				type: 'promptRequest',
				session_id: 's1',
				prompt_id: 'p3',
				kind: 'request_approval',
				payload: { title: 'Run shell command', detail: 'rm -rf /tmp/x' }
			},
			3
		);
		await vi.waitFor(() => expect(mocks.core_interaction_reply).toHaveBeenCalledTimes(1));
		expect(mocks.core_interaction_reply).toHaveBeenCalledWith({
			requestId: 'p3',
			ok: true,
			payload: { denied: { reason: 'User denied' } }
		});
	});

	/** Answered in another tab, or its turn was stopped. */
	it.each([
		['ask_user', mocks.askUserQuestion, { question: 'Which one?', options: [] }],
		['request_approval', mocks.askCommandApproval, { kind: 'command', detail: 'rm -r build' }]
	])('takes a resolved %s prompt down and answers nothing', async (kind, ask, payload) => {
		let signal: AbortSignal | undefined;
		ask.mockImplementationOnce(
			(req: { signal?: AbortSignal }, given?: AbortSignal) =>
				new Promise((resolve, reject) => {
					signal = given ?? req.signal;
					signal?.addEventListener('abort', () =>
						kind === 'ask_user'
							? reject(new DOMException('Aborted', 'AbortError'))
							: resolve('deny')
					);
				})
		);
		__emitCoreEventForTest({
			type: 'promptRequest',
			session_id: 's1',
			prompt_id: 'p9',
			kind,
			payload
		});
		await vi.waitFor(() => expect(ask).toHaveBeenCalled());
		__emitCoreEventForTest({ type: 'promptResolved', session_id: 's1', prompt_id: 'other' });
		expect(signal?.aborted).toBe(false);
		__emitCoreEventForTest({ type: 'promptResolved', session_id: 's1', prompt_id: 'p9' });
		expect(signal?.aborted).toBe(true);
		await new Promise((r) => setTimeout(r));
		expect(mocks.core_interaction_reply).not.toHaveBeenCalled();
	});
});
