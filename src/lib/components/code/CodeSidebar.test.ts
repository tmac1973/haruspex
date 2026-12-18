import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';

const ipc = vi.hoisted(() => ({
	openIds: [] as string[],
	claimsChanged: null as (() => void) | null
}));
vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({}, async (cmd: string) =>
		cmd === 'code_session_open_ids' ? ipc.openIds : undefined
	)
);
vi.mock('@tauri-apps/api/event', () => ({
	listen: vi.fn(async (event: string, cb: () => void) => {
		if (event === 'code://claims') ipc.claimsChanged = cb;
		return () => {
			if (ipc.claimsChanged === cb) ipc.claimsChanged = null;
		};
	})
}));
vi.mock('#lib/code/db.ts', () => ({
	listCodeSessions: vi.fn(async () => [
		{ id: 'a1', title: 'Fix lint', root: '/p/haruspex', updated_at: 2, forked_from: null },
		{ id: 'b1', title: 'New post', root: '/p/blog', updated_at: 9, forked_from: null },
		{ id: 'a2', title: 'Code tab', root: '/p/haruspex', updated_at: 5, forked_from: 'a1' },
		{ id: 'c1', title: '/init', root: '/p/cli', updated_at: 7, forked_from: null },
		{
			id: 'w1',
			title: 'Try it',
			root: '/p/blog-worktrees/try-it',
			updated_at: 1,
			forked_from: 'b1',
			worktree: '/p/blog-worktrees/try-it'
		}
	]),
	deleteCodeSession: vi.fn(),
	updateCodeSessionMeta: vi.fn()
}));
const store = vi.hoisted(() => {
	const getOpenSessions = vi.fn(() => []);
	return {
		openSession: vi.fn(async () => ({})),
		closeSession: vi.fn(),
		getActiveSessionId: vi.fn(() => 'a2'),
		getOpenSessions,
		// No other computer's sessions here: the open views are the local ones.
		getOpenViews: vi.fn(() => getOpenSessions()),
		deleteSession: vi.fn(async (): Promise<unknown> => ({ worktree: { kind: 'removed' } }))
	};
});
const toasts = vi.hoisted(() => ({ showToast: vi.fn() }));
vi.mock('#lib/stores/toasts.svelte.ts', () => toasts);
vi.mock('#lib/stores/code.svelte.ts', () => store);

const peers = vi.hoisted(() => ({ list: [] as unknown[] }));
vi.mock('#lib/peers/store.svelte.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/peers/store.svelte.ts')>()),
	peerViews: () => peers.list
}));

import CodeSidebar from './CodeSidebar.svelte';
import RowMenuHost from '#lib/components/RowMenuHost.svelte';

const remote = vi.hoisted(() => ({
	deleteRemoteSession: vi.fn(async () => {}),
	renameRemoteSession: vi.fn(async () => {})
}));
vi.mock('#lib/peers/remoteCodeSession.svelte.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/peers/remoteCodeSession.svelte.ts')>()),
	...remote
}));

/** Another computer as the sidebar reads it: live lists, or kept ones while offline. */
function peerView(
	name: string,
	{ online = true, lean = false }: { online?: boolean; lean?: boolean } = {}
) {
	return {
		id: name,
		config: { name },
		online,
		client: {
			lean,
			prompts: {},
			sessions: [
				{ id: `${name}-1`, title: `Work on ${name}`, root: '/srv/app', status: null, updatedAt: 1 }
			]
		},
		lastKnown: {
			sessions: [{ id: `${name}-old`, title: `Kept on ${name}`, root: '/srv/app', updatedAt: 1 }],
			chats: [],
			updatedAt: 1
		}
	};
}

beforeEach(() => {
	vi.clearAllMocks();
	peers.list = [];
	store.getOpenSessions.mockReturnValue([]);
	ipc.openIds = [];
	ipc.claimsChanged = null;
});

describe('CodeSidebar', () => {
	it('lists lone sessions flat and groups a folder that has several', async () => {
		render(CodeSidebar, { onNew: vi.fn() });
		await waitFor(() => screen.getByText('Fix lint'));
		const list = screen.getByRole('complementary', { name: 'Code sessions' });
		const top = [...list.querySelectorAll('.list > ul > li')].map(
			(li) => li.querySelector('.name, .folder-name')?.textContent
		);
		expect(top).toEqual(['New post', 'cli · new session', 'haruspex', 'Try it']);

		// A lone session shows its folder under the title.
		const post = screen.getByRole('button', { name: 'New post' });
		expect(post.querySelector('.meta')?.textContent).toMatch(/^blog · /);

		// The folder row: name, count, the full path in its tooltip, newest first inside.
		const folder = screen.getByTitle('/p/haruspex');
		expect(folder.getAttribute('aria-expanded')).toBe('true');
		expect(folder.querySelector('.count')?.textContent).toBe('2');
		const group = folder.closest('li') as HTMLElement;
		expect(
			within(group)
				.getAllByRole('button')
				.slice(1)
				.map((b) => b.getAttribute('aria-label'))
		).toEqual(['Code tab', 'Fix lint']);

		folder.click();
		await waitFor(() => expect(screen.queryByRole('button', { name: 'Fix lint' })).toBeNull());
	});

	it('marks the active session and opens one on click', async () => {
		render(CodeSidebar, { onNew: vi.fn() });
		const active = await waitFor(() => screen.getByRole('button', { name: 'Code tab' }));
		expect(active.classList.contains('active')).toBe(true);
		screen.getByRole('button', { name: 'New post' }).click();
		expect(store.openSession).toHaveBeenCalledWith('b1');
	});

	it('marks a fork with a branch glyph and names its source in the tooltip', async () => {
		render(CodeSidebar, { onNew: vi.fn() });
		const fork = await waitFor(() => screen.getByRole('button', { name: 'Code tab' }));
		expect(fork.querySelector('[data-testid="fork-glyph"]')).not.toBeNull();
		expect(fork.getAttribute('title')).toContain('Forked from "Fix lint"');
		const plain = screen.getByRole('button', { name: 'Fix lint' });
		expect(plain.querySelector('[data-testid="fork-glyph"]')).toBeNull();
	});

	it('keeps the sessions whose title or folder has every word typed, here and on other computers', async () => {
		peers.list = [peerView('demogorgon')];
		render(CodeSidebar, { onNew: vi.fn() });
		await waitFor(() => screen.getByText('Fix lint'));
		const box = screen.getByRole('searchbox', { name: 'Search sessions' });

		await fireEvent.input(box, { target: { value: 'blog' } });
		expect(screen.queryByText('Fix lint')).toBeNull();
		screen.getByText('New post');
		expect(screen.queryByRole('region', { name: 'On demogorgon' })?.textContent).not.toContain(
			'Work on demogorgon'
		);

		await fireEvent.input(box, { target: { value: 'work demogorgon' } });
		within(screen.getByRole('region', { name: 'On demogorgon' })).getByRole('button', {
			name: 'Work on demogorgon'
		});
		expect(screen.queryByText('New post')).toBeNull();

		await fireEvent.input(box, { target: { value: 'zzz' } });
		screen.getByText('No sessions match.');
	});
});

describe('deleting a session', () => {
	beforeEach(() => {
		render(RowMenuHost);
	});

	async function deleteFromMenu(name: string) {
		const row = await waitFor(() => screen.getByRole('button', { name }));
		await fireEvent.contextMenu(row);
		await fireEvent.click(screen.getByRole('menuitem', { name: 'Delete…' }));
	}

	it('offers to remove the worktree a fork was given, and says what happened', async () => {
		render(CodeSidebar, { onNew: vi.fn() });
		await deleteFromMenu('Try it');
		const box = screen.getByRole('checkbox') as HTMLInputElement;
		expect(box.checked).toBe(true);
		expect(screen.getByText(/Also remove its worktree/).textContent).toContain(
			'/p/blog-worktrees/try-it'
		);
		await fireEvent.click(screen.getByRole('button', { name: 'Delete' }));
		await waitFor(() =>
			expect(store.deleteSession).toHaveBeenCalledWith('w1', {
				removeWorktree: '/p/blog-worktrees/try-it'
			})
		);
		await waitFor(() =>
			expect(toasts.showToast).toHaveBeenCalledWith(
				'Removed the worktree /p/blog-worktrees/try-it. Its branch is kept.',
				{ kind: 'success' }
			)
		);
	});

	it('keeps a dirty worktree and says so', async () => {
		store.deleteSession.mockResolvedValueOnce({
			worktree: { kind: 'kept', reason: 'it has uncommitted changes.' }
		});
		render(CodeSidebar, { onNew: vi.fn() });
		await deleteFromMenu('Try it');
		await fireEvent.click(screen.getByRole('button', { name: 'Delete' }));
		await waitFor(() =>
			expect(toasts.showToast).toHaveBeenCalledWith(
				'Kept the worktree /p/blog-worktrees/try-it: it has uncommitted changes.',
				{ kind: 'info' }
			)
		);
	});

	it('leaves the worktree when the box is unticked, and offers none for other sessions', async () => {
		const { unmount } = render(CodeSidebar, { onNew: vi.fn() });
		await deleteFromMenu('Try it');
		await fireEvent.click(screen.getByRole('checkbox'));
		await fireEvent.click(screen.getByRole('button', { name: 'Delete' }));
		await waitFor(() =>
			expect(store.deleteSession).toHaveBeenCalledWith('w1', { removeWorktree: null })
		);
		unmount();
		render(CodeSidebar, { onNew: vi.fn() });
		await deleteFromMenu('New post');
		expect(screen.queryByRole('checkbox')).toBeNull();
	});

	it('marks a session open in its own window, and keeps the mark current', async () => {
		ipc.openIds = ['b1'];
		store.getOpenSessions.mockReturnValue([]);
		render(CodeSidebar, { onNew: vi.fn() });
		const post = await waitFor(() => screen.getByRole('button', { name: 'New post' }));
		await waitFor(() => expect(post.querySelector('[data-testid="window-mark"]')).not.toBeNull());
		expect(post.getAttribute('title')).toContain('Open in its own window');
		expect(
			screen.getByRole('button', { name: 'Fix lint' }).querySelector('.window-mark')
		).toBeNull();

		// Re-attached: Rust announces the change, and the mark goes.
		ipc.openIds = [];
		ipc.claimsChanged?.();
		await waitFor(() => expect(post.querySelector('[data-testid="window-mark"]')).toBeNull());

		// Detached again.
		ipc.openIds = ['b1'];
		ipc.claimsChanged?.();
		await waitFor(() => expect(post.querySelector('[data-testid="window-mark"]')).not.toBeNull());
	});

	it('does not mark a session that is a sub-tab here', async () => {
		ipc.openIds = ['b1'];
		store.getOpenSessions.mockReturnValue([
			{ id: 'b1', title: 'New post', status: 'idle' }
		] as never);
		render(CodeSidebar, { onNew: vi.fn() });
		const post = await waitFor(() => screen.getByRole('button', { name: 'New post' }));
		await new Promise((r) => setTimeout(r, 0));
		expect(post.querySelector('[data-testid="window-mark"]')).toBeNull();
	});

	it("lists each other computer's sessions under its name, greyed while it's offline", async () => {
		peers.list = [
			peerView('desk-pc'),
			peerView('nas', { online: false }),
			peerView('tablet', { lean: true })
		];
		render(CodeSidebar, { onNew: vi.fn() });
		const desk = await screen.findByRole('region', { name: 'On desk-pc' });
		within(desk).getByRole('button', { name: 'Work on desk-pc' });
		const nas = screen.getByRole('region', { name: 'On nas' });
		expect(nas.textContent).toContain('· offline');
		const kept = within(nas).getByRole('button', { name: 'Kept on nas' });
		expect(kept.classList.contains('offline')).toBe(true);
		// In lean mode a computer has no Code sessions to show.
		expect(screen.queryByRole('region', { name: 'On tablet' })).toBeNull();
	});
});

describe("another computer's sessions", () => {
	beforeEach(() => {
		render(RowMenuHost);
	});

	it('renames and deletes one there from its menu', async () => {
		peers.list = [peerView('demogorgon')];
		render(CodeSidebar, { onNew: vi.fn() });
		const row = await waitFor(() => screen.getByRole('button', { name: 'Work on demogorgon' }));

		await fireEvent.contextMenu(row);
		await fireEvent.click(screen.getByRole('menuitem', { name: 'Rename' }));
		const input = screen.getByRole('textbox', { name: 'Session name' });
		await fireEvent.input(input, { target: { value: 'Ship it' } });
		await fireEvent.keyDown(input, { key: 'Enter' });
		expect(remote.renameRemoteSession).toHaveBeenCalledWith(
			peers.list[0],
			'demogorgon-1',
			'Ship it'
		);

		await fireEvent.contextMenu(screen.getByRole('button', { name: 'Work on demogorgon' }));
		await fireEvent.click(screen.getByRole('menuitem', { name: 'Delete…' }));
		await fireEvent.click(screen.getByRole('button', { name: 'Delete' }));
		expect(remote.deleteRemoteSession).toHaveBeenCalledWith(peers.list[0], 'demogorgon-1');
	});
});

describe('selecting sessions', () => {
	beforeEach(() => {
		render(RowMenuHost);
	});

	it('selects a range with shift-click and deletes them here and on another computer', async () => {
		peers.list = [peerView('demogorgon')];
		render(CodeSidebar, { onNew: vi.fn() });
		await waitFor(() => screen.getByText('Fix lint'));
		await fireEvent.click(screen.getByRole('button', { name: 'Select' }));

		// Clicking a row selects it rather than opening it.
		await fireEvent.click(screen.getByRole('button', { name: 'New post' }));
		expect(store.openSession).not.toHaveBeenCalled();
		await fireEvent.click(screen.getByLabelText('Select Code tab'), { shiftKey: true });
		// The rows between: the cli session and the folder's first.
		expect((screen.getByLabelText('Select cli · new session') as HTMLInputElement).checked).toBe(
			true
		);
		expect((screen.getByLabelText('Select Fix lint') as HTMLInputElement).checked).toBe(false);
		await fireEvent.click(screen.getByLabelText('Select Work on demogorgon'));

		// No row menu while selecting.
		await fireEvent.contextMenu(screen.getByRole('button', { name: 'Fix lint' }));
		expect(screen.queryByRole('menuitem')).toBeNull();

		await fireEvent.click(screen.getByRole('button', { name: 'Delete 4' }));
		screen.getByText(/3 on this computer, 1 on demogorgon/);
		await fireEvent.click(screen.getByRole('button', { name: 'Delete' }));
		await waitFor(() => expect(remote.deleteRemoteSession).toHaveBeenCalled());
		expect(store.deleteSession.mock.calls.map((c) => (c as unknown[])[0])).toEqual([
			'b1',
			'c1',
			'a2'
		]);
		// Worktrees stay.
		expect(store.deleteSession).toHaveBeenCalledWith('b1', { removeWorktree: null });
		expect(remote.deleteRemoteSession).toHaveBeenCalledWith(peers.list[0], 'demogorgon-1');
		// Select mode ends.
		expect(screen.queryByLabelText('Select New post')).toBeNull();
	});

	it("selects all shown, but not a closed folder's or an offline computer's", async () => {
		peers.list = [peerView('nas', { online: false })];
		render(CodeSidebar, { onNew: vi.fn() });
		await waitFor(() => screen.getByText('Fix lint'));
		await fireEvent.click(screen.getByTitle('/p/haruspex'));
		await fireEvent.click(screen.getByRole('button', { name: 'Select' }));
		expect((screen.getByLabelText('Select Kept on nas') as HTMLInputElement).disabled).toBe(true);
		await fireEvent.click(screen.getByRole('button', { name: 'Select all shown' }));
		screen.getByRole('button', { name: 'Delete 3' });
		await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
		expect(screen.queryByRole('button', { name: /^Delete \d/ })).toBeNull();
	});

	it('says how many it could not delete because a window has them', async () => {
		store.deleteSession.mockResolvedValueOnce(false);
		render(CodeSidebar, { onNew: vi.fn() });
		await waitFor(() => screen.getByText('Fix lint'));
		await fireEvent.click(screen.getByRole('button', { name: 'Select' }));
		await fireEvent.click(screen.getByLabelText('Select New post'));
		await fireEvent.click(screen.getByRole('button', { name: 'Delete 1' }));
		await fireEvent.click(screen.getByRole('button', { name: 'Delete' }));
		await waitFor(() =>
			expect(toasts.showToast).toHaveBeenCalledWith(
				'One is open in a window of its own. Close it there first.'
			)
		);
	});
});
