import { invoke } from '@tauri-apps/api/core';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invokeArgs, invokeRouter } from '#lib/testing/invoke.ts';
import type { EmailAccount } from '#lib/stores/settings.ts';
import type { CoreEphemeralTurnArgs } from '#lib/ipc/gen/CoreEphemeralTurnArgs.ts';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

import { draftReply } from './draftReply';
import { anyDraftInFlight } from '#lib/home/draftsInFlight.svelte.ts';

const account = { id: 'w', label: 'Work', sendEnabled: true } as EmailAccount;
const REPLY = {
	to: ['dana@example.com'],
	ccAll: ['lee@example.com'],
	subject: 'Re: Invoice overdue',
	inReplyTo: '<a1@example.com>',
	references: ['<a0@example.com>', '<a1@example.com>'],
	quoted: 'On Mon, Dana wrote:\n> Please pay by Friday.'
};

function route(turn: () => unknown): void {
	vi.mocked(invoke).mockImplementation(
		invokeRouter({ email_reply_context: REPLY, email_cancel: null, core_ephemeral_turn: turn })
	);
}

beforeEach(() => {
	vi.mocked(invoke).mockReset();
	route(() => ({ finalText: 'x' }));
});

describe('draftReply', () => {
	it('passes the threading through to the draft, with the model’s text as the body', async () => {
		route(() => ({ finalText: ' Paid today. \n' }));
		const deltas: string[] = [];
		const draft = await draftReply({
			account,
			messageId: '7:1',
			instruction: 'say it is paid',
			onDelta: (t) => deltas.push(t),
			signal: new AbortController().signal
		});
		expect(draft).toEqual({
			accountId: 'w',
			to: ['dana@example.com'],
			cc: [],
			subject: 'Re: Invoice overdue',
			body: 'Paid today.',
			quoted: REPLY.quoted,
			inReplyTo: '<a1@example.com>',
			references: ['<a0@example.com>', '<a1@example.com>']
		});
		expect(deltas).toEqual([' Paid today. \n']);
		const { req } = invokeArgs<CoreEphemeralTurnArgs>(vi.mocked(invoke), 'core_ephemeral_turn');
		expect(req.userMessage).toContain('How to reply: say it is paid');
		expect(req.userMessage).toContain('> Please pay by Friday.');
		expect(req.thinkingEnabled).toBe(false);
		expect(req.overrideTools ?? null).toBeNull();
	});

	it('counts as in flight from start to finish, even when it fails', async () => {
		const seen: boolean[] = [];
		route(() => {
			seen.push(anyDraftInFlight());
			throw new Error('server went away');
		});
		await expect(
			draftReply({
				account,
				messageId: '7:1',
				instruction: '',
				onDelta: () => {},
				signal: new AbortController().signal
			})
		).rejects.toThrow('server went away');
		expect(seen).toEqual([true]);
		expect(anyDraftInFlight()).toBe(false);
	});

	it('Stop cancels the core turn by its id and ends the draft at once', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				email_reply_context: REPLY,
				email_cancel: null,
				// The model never answers.
				core_ephemeral_turn: () => new Promise(() => {}),
				core_ephemeral_cancel: true
			})
		);
		const stop = new AbortController();
		const draft = draftReply({
			account,
			messageId: '7:1',
			instruction: '',
			onDelta: () => {},
			signal: stop.signal
		});
		await vi.waitFor(() =>
			expect(vi.mocked(invoke).mock.calls.some(([c]) => c === 'core_ephemeral_turn')).toBe(true)
		);
		stop.abort();
		await expect(draft).rejects.toBeDefined();

		const { req } = invokeArgs<CoreEphemeralTurnArgs>(vi.mocked(invoke), 'core_ephemeral_turn');
		expect(req.requestId).toMatch(/^draft-reply-/);
		const cancel = invokeArgs<{ requestId: string }>(vi.mocked(invoke), 'core_ephemeral_cancel');
		expect(cancel.requestId).toBe(req.requestId);
		expect(anyDraftInFlight()).toBe(false);
	});
});
