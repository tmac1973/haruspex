import { afterEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
	noteExternalConversation: vi.fn()
}));

vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);
vi.mock('#lib/stores/chat.svelte.ts', () => ({
	noteExternalConversation: mocks.noteExternalConversation
}));

import { listen } from '@tauri-apps/api/event';
import { forgetRemoteActivity, getRemoteActivity } from '#lib/remote/activity.svelte.ts';
import {
	applyGuestActivity,
	startGuestActivity,
	stopGuestActivity,
	type GuestActivityEvent
} from '#lib/remote/activityEvents.ts';

const prompt: GuestActivityEvent = {
	kind: 'prompt',
	sessionId: 's1',
	label: 'Dave',
	prompt: 'what is rust?',
	conversationId: 'remote-s1',
	title: 'Dave: what is rust?'
};

afterEach(() => {
	forgetRemoteActivity();
	stopGuestActivity();
	vi.mocked(listen).mockReset();
	mocks.noteExternalConversation.mockReset();
});

describe('what the owner sees of a guest', () => {
	it("follows a turn from the question to its answer, and lists the guest's thread", () => {
		applyGuestActivity(prompt);
		expect(getRemoteActivity()).toMatchObject([
			{ sessionId: 's1', label: 'Dave', prompt: 'what is rust?', state: 'waiting' }
		]);
		expect(mocks.noteExternalConversation).toHaveBeenCalledWith('remote-s1', 'Dave: what is rust?');

		applyGuestActivity({ kind: 'admitted', sessionId: 's1' });
		expect(getRemoteActivity()[0].state).toBe('thinking');

		applyGuestActivity({ kind: 'answer', sessionId: 's1', text: 'A language' });
		expect(getRemoteActivity()[0]).toMatchObject({ state: 'answering', answer: 'A language' });

		applyGuestActivity({ kind: 'finished', sessionId: 's1', failed: false, text: 'A language.' });
		expect(getRemoteActivity()[0]).toMatchObject({ state: 'done', answer: 'A language.' });
	});

	it('shows a turn that failed as failed, with why', () => {
		applyGuestActivity(prompt);
		applyGuestActivity({ kind: 'finished', sessionId: 's1', failed: true, text: 'no model' });
		expect(getRemoteActivity()[0]).toMatchObject({ state: 'failed', answer: 'no model' });
	});

	it('listens once, however often it is started', async () => {
		const unlisten = vi.fn();
		vi.mocked(listen).mockResolvedValue(unlisten);
		await Promise.all([startGuestActivity(), startGuestActivity()]);
		await startGuestActivity();
		expect(vi.mocked(listen)).toHaveBeenCalledTimes(1);
		expect(vi.mocked(listen).mock.calls[0][0]).toBe('remote://activity');

		// What Rust sends is applied as it arrives.
		const handler = vi.mocked(listen).mock.calls[0][1] as (e: {
			payload: GuestActivityEvent;
		}) => void;
		handler({ payload: prompt });
		expect(getRemoteActivity()).toHaveLength(1);

		stopGuestActivity();
		expect(unlisten).toHaveBeenCalledTimes(1);
	});
});
