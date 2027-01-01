import { afterEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
	sendRpcLeaving: vi.fn(),
	sessions: [] as { boundSessionId: number | null }[]
}));
vi.mock('#lib/ipc/transport.ts', () => ({ sendRpcLeaving: mocks.sendRpcLeaving }));
vi.mock('#lib/stores/shell.svelte.ts', () => ({ getShellSessions: () => mocks.sessions }));

import { endShellsWithPage } from '#lib/shell/pageShells.ts';

const pagehide = (persisted: boolean) =>
	window.dispatchEvent(Object.assign(new Event('pagehide'), { persisted }));

describe('endShellsWithPage', () => {
	afterEach(() => mocks.sendRpcLeaving.mockReset());

	it("ends each of the page's shells as it closes, one still starting aside", () => {
		mocks.sessions = [{ boundSessionId: 4 }, { boundSessionId: null }, { boundSessionId: 7 }];
		const stop = endShellsWithPage();
		pagehide(false);
		expect(mocks.sendRpcLeaving.mock.calls).toEqual([
			['shell_kill', { sessionId: 4 }],
			['shell_kill', { sessionId: 7 }]
		]);
		stop();
		pagehide(false);
		expect(mocks.sendRpcLeaving).toHaveBeenCalledTimes(2);
	});

	it('leaves them to a page the Back button can show again', () => {
		mocks.sessions = [{ boundSessionId: 4 }];
		const stop = endShellsWithPage();
		pagehide(true);
		expect(mocks.sendRpcLeaving).not.toHaveBeenCalled();
		stop();
	});
});
