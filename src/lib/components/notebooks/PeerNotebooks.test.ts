import { describe, it, expect, vi, beforeEach } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { pickFromRowMenu, renderRowMenuHost } from '#lib/testing/rowMenu.ts';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({})
);

const m = vi.hoisted(() => ({
	ops: [] as Record<string, unknown>[],
	list: [] as unknown[],
	fail: null as string | null,
	openId: null as string | null,
	closeNotebook: vi.fn(),
	showToast: vi.fn()
}));

vi.mock('#lib/stores/notebooks.svelte.ts', () => ({
	closeNotebook: m.closeNotebook,
	getOpenBackend: () => ({ peerId: 'desk' }),
	getOpenNotebookId: () => m.openId,
	openNotebookOn: vi.fn()
}));
vi.mock('#lib/stores/toasts.svelte.ts', () => ({ showToast: m.showToast }));

const peer = {
	id: 'desk',
	config: { name: 'desk-pc' },
	online: true,
	client: {
		notebooksOff: false,
		onNotebookChanged: () => () => {},
		op: async (o: Record<string, unknown>) => {
			m.ops.push(o);
			if (o.type === 'notebooks.list') return m.list;
			if (m.fail) throw new Error(m.fail);
			return {};
		}
	}
};
vi.mock('#lib/peers/store.svelte.ts', () => ({ peerViews: () => [peer] }));

import PeerNotebooks from './PeerNotebooks.svelte';

const trip = { id: 'n1', title: 'Trip', pinned: false, tags: [], card_count: 2, updated_at: 1 };

beforeEach(() => {
	vi.clearAllMocks();
	m.ops = [];
	m.list = [trip];
	m.fail = null;
	m.openId = null;
	renderRowMenuHost();
});

const row = () => screen.getByText('Trip').closest('button')!;
const changes = () => m.ops.filter((o) => o.type !== 'notebooks.list');

describe("another computer's notebooks", () => {
	it('renames one there, and reads the list again', async () => {
		render(PeerNotebooks);
		await waitFor(() => row());
		await pickFromRowMenu(row(), 'Rename');
		const input = screen.getByRole('textbox', { name: 'Notebook title' });
		await fireEvent.input(input, { target: { value: ' Holiday ' } });
		await fireEvent.keyDown(input, { key: 'Enter' });
		await fireEvent.blur(input);
		expect(changes()).toEqual([{ type: 'notebooks.rename', notebookId: 'n1', title: 'Holiday' }]);
		await waitFor(() => expect(m.ops.filter((o) => o.type === 'notebooks.list')).toHaveLength(2));
	});

	it('pins one there', async () => {
		render(PeerNotebooks);
		await waitFor(() => row());
		await pickFromRowMenu(row(), 'Pin to top');
		expect(changes()).toEqual([{ type: 'notebooks.pin', notebookId: 'n1', pinned: true }]);
	});

	it('moves the open one to Trash there, closing it here', async () => {
		m.openId = 'n1';
		render(PeerNotebooks);
		await waitFor(() => row());
		await pickFromRowMenu(row(), 'Move to Trash');
		expect(m.closeNotebook).toHaveBeenCalled();
		expect(changes()).toEqual([{ type: 'notebooks.trash', notebookId: 'n1' }]);
		await waitFor(() => expect(m.showToast).toHaveBeenCalledWith('Moved to Trash on desk-pc.'));
	});

	it('says why when that computer refuses', async () => {
		m.fail = 'not allowed';
		render(PeerNotebooks);
		await waitFor(() => row());
		await pickFromRowMenu(row(), 'Pin to top');
		await waitFor(() =>
			expect(m.showToast).toHaveBeenCalledWith("Couldn't pin it: not allowed", { kind: 'error' })
		);
	});
});
