import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
	here: 'main',
	open: [] as string[],
	code_session_list: vi.fn(),
	db_list_conversations: vi.fn()
}));

vi.mock('@tauri-apps/api/window', () => ({
	getCurrentWindow: () => ({ label: mocks.here })
}));
vi.mock('@tauri-apps/api/webviewWindow', () => ({
	WebviewWindow: {
		getByLabel: async (label: string) => (mocks.open.includes(label) ? { label } : null)
	}
}));
vi.mock('#lib/ipc/rpc.ts', () => ({
	rpc: {
		code_session_list: mocks.code_session_list,
		db_list_conversations: mocks.db_list_conversations
	}
}));

import { BROWSER_ANSWERS_MS, browserOrigin } from '#lib/stores/browserPrompts.ts';

const waits = () => new AbortController().signal;

/** What `browserOrigin` says once a browser has had its time to answer. */
async function asked(sessionId: string, answered = waits()) {
	const origin = browserOrigin(sessionId, answered);
	await vi.advanceTimersByTimeAsync(BROWSER_ANSWERS_MS);
	return origin;
}

describe('browserOrigin', () => {
	beforeEach(() => {
		vi.useFakeTimers();
		mocks.here = 'main';
		mocks.open = ['main'];
		mocks.code_session_list.mockResolvedValue([{ id: 's1', title: 'Fix the tests', root: '/r' }]);
		mocks.db_list_conversations.mockResolvedValue([{ id: 'c1', title: 'Paint' }]);
	});
	afterEach(() => vi.useRealTimers());

	it.each([
		['s1', 'From Remote control: Fix the tests'],
		['c1', 'From Remote control: Paint'],
		['7', 'From Remote control']
	])('names what the turn of %s belongs to', async (sessionId, label) => {
		expect(await asked(sessionId)).toMatchObject({ label });
	});

	it('still asks when the names can’t be read', async () => {
		mocks.code_session_list.mockRejectedValue(new Error('locked'));
		mocks.db_list_conversations.mockRejectedValue(new Error('locked'));
		expect(await asked('s1')).toMatchObject({ label: 'From Remote control' });
	});

	it.each(['code-s1', 'shell-s1'])('is for the pop-out %s, not the main window', async (popOut) => {
		mocks.open = ['main', popOut];
		expect(await asked('s1')).toBeNull();
		mocks.here = popOut;
		expect(await asked('s1')).not.toBeNull();
	});

	it('is for no other window', async () => {
		mocks.here = 'code-other';
		expect(await asked('s1')).toBeNull();
	});

	it('leaves a guest’s question to the guest', async () => {
		expect(await asked('guest-abc-0')).toBeNull();
	});

	it('opens nothing for a question the browser answers at once', async () => {
		const answered = new AbortController();
		const origin = browserOrigin('s1', answered.signal);
		await vi.advanceTimersByTimeAsync(BROWSER_ANSWERS_MS - 1);
		answered.abort();
		await vi.advanceTimersByTimeAsync(1);
		expect(await origin).toBeNull();
	});
});
