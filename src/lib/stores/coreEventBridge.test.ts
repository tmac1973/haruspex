import { beforeEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
	askUserQuestion: vi.fn(),
	askCommandApproval: vi.fn(),
	core_interaction_reply: vi.fn(),
	browser_prompts_open: vi.fn(),
	browserOrigin: vi.fn(),
	isTauriRuntime: vi.fn(() => false)
}));

vi.mock('#lib/ipc/transport.ts', () => ({
	isTauriRuntime: mocks.isTauriRuntime
}));

vi.mock('#lib/ipc/rpc.ts', () => ({
	rpc: {
		core_interaction_reply: mocks.core_interaction_reply,
		browser_prompts_open: mocks.browser_prompts_open
	}
}));

vi.mock('#lib/ipc/events.ts', () => ({ subscribeCoreEvents: async () => () => {} }));

vi.mock('#lib/stores/browserPrompts.ts', () => ({ browserOrigin: mocks.browserOrigin }));

vi.mock('#lib/stores/userQuestion.svelte.ts', () => ({
	askUserQuestion: mocks.askUserQuestion
}));

// Only the dialog is faked: the approval router keeps "for this session" in
// the real store.
vi.mock('#lib/stores/codeCommandApproval.svelte.ts', async (original) => ({
	...(await original<typeof import('#lib/stores/codeCommandApproval.svelte.ts')>()),
	askCommandApproval: mocks.askCommandApproval
}));

import { approveSession, codeApprovalKey } from '#lib/stores/codeCommandApproval.svelte.ts';
import { registerSessionCheckpointHandler } from '#lib/agent/checkpointGate.ts';
import type { CheckpointDecision } from '#lib/agent/turnTypes.ts';
import {
	__emitCoreEventForTest,
	askOpenPrompts,
	registerCoreEventListener,
	startCoreEventBridge,
	stopCoreEventBridge
} from '#lib/stores/coreEventBridge.svelte.ts';
import { getPendingConflict, resolveConflict } from '#lib/stores/fileConflict.svelte.ts';
import { getPendingApproval, resolveApproval } from '#lib/stores/sandboxApproval.svelte.ts';
import { getPendingSkillApproval, resolveSkillApproval } from '#lib/stores/skillApproval.svelte.ts';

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

	it('shows a skill the model wants to save, and sends core the edited text', async () => {
		__emitCoreEventForTest({
			type: 'promptRequest',
			session_id: '4',
			prompt_id: 'p5',
			kind: 'open_review_editor',
			payload: {
				session_id: '4',
				kind: 'skill',
				payload: { kind: 'skill', name: 'tidy', dir: '/skills/tidy', text: 'draft', root: null }
			}
		});
		await vi.waitFor(() => expect(getPendingSkillApproval()?.name).toBe('tidy'));
		await getPendingSkillApproval()!.save('edited');
		resolveSkillApproval({ kind: 'saved', edited: true });
		await vi.waitFor(() =>
			expect(mocks.core_interaction_reply).toHaveBeenCalledWith({
				requestId: 'p5',
				ok: true,
				payload: { accepted: true, payload: { text: 'edited' } }
			})
		);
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

	describe('at the step limit of a turn that this page doesn’t run', () => {
		const limit = (session_id: string, prompt_id: string, turnId = 'turn-1') =>
			({
				type: 'promptRequest',
				session_id,
				prompt_id,
				kind: 'request_checkpoint',
				payload: { sessionId: session_id, turnId, kind: 'step_limit', stepsTaken: 5 }
			}) as never;
		const settled = () => new Promise((r) => setTimeout(r));

		it('leaves the question to the page that has the session, and asks once it comes to it', async () => {
			__emitCoreEventForTest(limit('code-1', 'left'));
			await settled();
			expect(mocks.core_interaction_reply).not.toHaveBeenCalled();

			const asked = vi.fn(async () => ({ action: 'continue' }) as const);
			const leave = registerSessionCheckpointHandler('code-1', asked);
			askOpenPrompts([limit('code-1', 'left')]);
			await vi.waitFor(() => expect(mocks.core_interaction_reply).toHaveBeenCalledTimes(1));
			expect(mocks.core_interaction_reply).toHaveBeenCalledWith(
				expect.objectContaining({ requestId: 'left', ok: true })
			);
			expect(asked).toHaveBeenCalledTimes(1);
			leave();
		});

		it('asks in the tab that shows the session, once however often core tells it', async () => {
			let answer: (decision: CheckpointDecision) => void = () => {};
			const asked = vi.fn(() => new Promise<CheckpointDecision>((r) => (answer = r)));
			const leave = registerSessionCheckpointHandler('placed-1', asked);
			__emitCoreEventForTest(limit('placed-1', 'placed'));
			// The stream was cut off and came back.
			__emitCoreEventForTest(limit('placed-1', 'placed'));
			await settled();
			expect(asked).toHaveBeenCalledTimes(1);
			expect(mocks.core_interaction_reply).not.toHaveBeenCalled();

			answer({ action: 'unlimited' });
			await vi.waitFor(() =>
				expect(mocks.core_interaction_reply).toHaveBeenCalledWith({
					requestId: 'placed',
					ok: true,
					payload: { action: 'unlimited' }
				})
			);
			leave();
		});

		it('says nothing when its bar closes without an answer', async () => {
			const leave = registerSessionCheckpointHandler('closed-1', () =>
				Promise.reject(new DOMException('Aborted', 'AbortError'))
			);
			__emitCoreEventForTest(limit('closed-1', 'closed'));
			await settled();
			expect(mocks.core_interaction_reply).not.toHaveBeenCalled();
			leave();
		});

		/** Its thread is gone with the page that sent it: nobody else could answer. */
		it('wraps up a Shell turn, as before', async () => {
			__emitCoreEventForTest(limit('3', 'shell', 'shell-turn-1'));
			await vi.waitFor(() =>
				expect(mocks.core_interaction_reply).toHaveBeenCalledWith(
					expect.objectContaining({ requestId: 'shell', payload: { action: 'wrap_up' } })
				)
			);
		});
	});

	describe('in the desktop’s window', () => {
		const origin = { peerId: 'remote-control', name: 'Remote control' };
		const question = (prompt_id: string) =>
			({
				type: 'promptRequest',
				session_id: 's1',
				prompt_id,
				kind: 'ask_user',
				payload: { question: 'Which?', options: ['Red'] }
			}) as never;
		const command = (session: string, prompt_id: string) =>
			({
				type: 'promptRequest',
				session_id: session,
				prompt_id,
				kind: 'request_approval',
				payload: { session_id: session, kind: 'command', detail: 'rm -r build' }
			}) as never;
		const settled = () => new Promise((r) => setTimeout(r));

		beforeEach(() => {
			mocks.isTauriRuntime.mockReturnValue(true);
			mocks.browserOrigin.mockReset().mockResolvedValue(origin);
			mocks.browser_prompts_open.mockReset().mockResolvedValue([]);
		});

		it('asks what a browser’s turn asks, says where from, and answers', async () => {
			mocks.askUserQuestion.mockResolvedValueOnce({ kind: 'selected', labels: ['Red'] });
			__emitCoreEventForTest(question('w1'));
			await vi.waitFor(() =>
				expect(mocks.core_interaction_reply).toHaveBeenCalledWith({
					requestId: 'w1',
					ok: true,
					payload: { answer: 'Red' }
				})
			);
			expect(mocks.askUserQuestion).toHaveBeenCalledWith(
				expect.objectContaining({ question: 'Which?', origin }),
				expect.any(AbortSignal)
			);
		});

		it('opens and answers nothing that isn’t this window’s to show', async () => {
			mocks.browserOrigin.mockResolvedValue(null);
			__emitCoreEventForTest(question('w2'));
			await settled();
			expect(mocks.askUserQuestion).not.toHaveBeenCalled();
			expect(mocks.core_interaction_reply).not.toHaveBeenCalled();
		});

		it('asks at its start what was asked before it opened', async () => {
			mocks.askUserQuestion.mockResolvedValueOnce({ kind: 'selected', labels: ['Red'] });
			mocks.browser_prompts_open.mockResolvedValue([question('w3')]);
			await startCoreEventBridge();
			await vi.waitFor(() =>
				expect(mocks.core_interaction_reply).toHaveBeenCalledWith(
					expect.objectContaining({ requestId: 'w3', ok: true })
				)
			);
			stopCoreEventBridge();
		});

		it('doesn’t allow a browser’s command for what was allowed here', async () => {
			approveSession(codeApprovalKey('s7'));
			mocks.askCommandApproval.mockResolvedValueOnce('allow_session');
			__emitCoreEventForTest(command('s7', 'w4'));
			await vi.waitFor(() => expect(mocks.core_interaction_reply).toHaveBeenCalledTimes(1));
			expect(mocks.askCommandApproval).toHaveBeenCalledWith(expect.objectContaining({ origin }));

			// "For this session" covers the browser's next one.
			__emitCoreEventForTest(command('s7', 'w5'));
			await vi.waitFor(() => expect(mocks.core_interaction_reply).toHaveBeenCalledTimes(2));
			expect(mocks.askCommandApproval).toHaveBeenCalledTimes(1);
		});

		it('leaves a browser’s shell at its step limit to the browser', async () => {
			__emitCoreEventForTest({
				type: 'promptRequest',
				session_id: '3',
				prompt_id: 'w6',
				kind: 'request_checkpoint',
				payload: { sessionId: '3', turnId: 'shell-turn-9', kind: 'step_limit', stepsTaken: 5 }
			} as never);
			await settled();
			expect(mocks.core_interaction_reply).not.toHaveBeenCalled();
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
