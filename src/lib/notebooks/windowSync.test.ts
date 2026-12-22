import { describe, it, expect, vi, beforeEach } from 'vitest';

const mocks = vi.hoisted(() => ({
	label: 'main'
}));

vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);
vi.mock('@tauri-apps/api/webviewWindow', () => ({
	getCurrentWebviewWindow: () => ({ label: mocks.label })
}));

import { emitTo, listen } from '@tauri-apps/api/event';
import { forwardToMain, listenForNotebookChanges, NOTEBOOK_CHANGED_EVENT } from './windowSync';

beforeEach(() => {
	vi.mocked(emitTo).mockClear();
	vi.mocked(listen).mockClear();
});

describe('notebook changes across windows', () => {
	it('a detached window passes its change to the main window', () => {
		mocks.label = 'shell-7';
		forwardToMain({ notebookId: 'nb', cardIds: ['c1'] });
		expect(vi.mocked(emitTo)).toHaveBeenCalledWith('main', NOTEBOOK_CHANGED_EVENT, {
			notebookId: 'nb',
			cardIds: ['c1']
		});
	});

	it('the main window keeps its own changes to itself', () => {
		mocks.label = 'main';
		forwardToMain({ notebookId: 'nb', cardIds: [] });
		expect(vi.mocked(emitTo)).not.toHaveBeenCalled();
	});

	it('the main window applies what others pass on', async () => {
		const apply = vi.fn();
		await listenForNotebookChanges(apply);
		const [event, handler] = vi.mocked(listen).mock.calls[0] as unknown as [
			string,
			(e: { payload: unknown }) => void
		];
		expect(event).toBe(NOTEBOOK_CHANGED_EVENT);
		handler({ payload: { notebookId: 'nb', cardIds: ['c2'] } });
		expect(apply).toHaveBeenCalledWith({ notebookId: 'nb', cardIds: ['c2'] });
	});
});
