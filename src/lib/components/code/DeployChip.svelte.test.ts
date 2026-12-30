import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { tick } from 'svelte';

const mocks = vi.hoisted(() => ({
	rpc: {
		deploy_state: vi.fn(),
		deploy_publish: vi.fn(),
		deploy_publish_cancel: vi.fn(async () => {}),
		deploy_changes: vi.fn(),
		deploy_push: vi.fn(),
		deploy_reconnect: vi.fn(),
		deploy_target_forget: vi.fn()
	},
	openInBrowser: vi.fn(async () => {}),
	showToast: vi.fn(),
	heard: null as ((event: { type: string }) => void) | null
}));
vi.mock('#lib/ipc/rpc.ts', () => ({ rpc: mocks.rpc }));
vi.mock('#lib/stores/coreEventBridge.svelte.ts', () => ({
	registerCoreEventListener: (heard: (event: { type: string }) => void) => {
		mocks.heard = heard;
		return () => {};
	}
}));
vi.mock('#lib/utils/openInBrowser.ts', () => ({ openInBrowser: mocks.openInBrowser }));
vi.mock('#lib/stores/toasts.svelte.ts', () => ({ showToast: mocks.showToast }));

const server = vi.hoisted(() => ({ on: false }));
vi.mock('#lib/stores/appToolchest.svelte.ts', () => ({
	deployOffered: () => server.on
}));
vi.mock('./AddDeployDialog.svelte', () => ({ default: () => {} }));

import DeployChip from './DeployChip.svelte';
import { SessionDeploy } from '#lib/code/sessionDeploy.svelte.ts';
import type { CodeSessionView } from '#lib/code/sessionView.ts';
import type { DeployState } from '#lib/ipc/gen/DeployState.ts';

const A = { id: 'a'.repeat(40), subject: 'add a' };
const B = { id: 'b'.repeat(40), subject: 'add b' };
const { rpc } = mocks;

function state(over: Partial<DeployState> = {}): DeployState {
	return {
		target: {
			app: 'game',
			branch: 'main',
			previewUrl: 'http://game-preview.localhost',
			liveUrl: 'http://game.localhost'
		},
		appPage: 'http://localhost:8080/apps/game',
		problem: null,
		detail: null,
		sync: 'synced',
		preview: A,
		live: B,
		unpushed: 0,
		uncommitted: 0,
		...over
	} as DeployState;
}

async function show(first: DeployState | null, over: { readOnly?: boolean } = {}) {
	rpc.deploy_state.mockResolvedValue(first);
	const session = $state({
		root: '/p',
		busy: false,
		readOnly: false,
		addToDraft: vi.fn(),
		...over
	});
	const deploy = new SessionDeploy({ id: 's1' });
	const view = render(DeployChip, {
		props: { session: session as unknown as CodeSessionView, deploy }
	});
	await waitFor(() => expect(deploy.reads).toBe(1));
	await tick();
	return { session, deploy, view };
}
const publish = () => screen.getByTestId<HTMLButtonElement>('deploy-publish');

beforeEach(() => vi.clearAllMocks());

describe('DeployChip', () => {
	it('shows nothing for a project that deploys nowhere', async () => {
		await show(null);
		expect(screen.queryByTestId('deploy-chip')).toBeNull();
		expect(screen.queryByTestId('deploy-add')).toBeNull();
	});

	it('looks again when an admin changed who may deploy', async () => {
		await show(null);
		const before = rpc.deploy_state.mock.calls.length;
		mocks.heard?.({ type: 'memoryChanged' });
		expect(rpc.deploy_state).toHaveBeenCalledTimes(before);
		mocks.heard?.({ type: 'accessChanged' });
		await waitFor(() => expect(rpc.deploy_state).toHaveBeenCalledTimes(before + 1));
	});

	it('offers to deploy one once App Toolchest is connected, but not from a read-only session', async () => {
		server.on = true;
		const { view } = await show(null);
		expect(screen.getByTestId('deploy-add').textContent).toContain('Deploy…');
		view.unmount();
		await show(null, { readOnly: true });
		expect(screen.queryByTestId('deploy-add')).toBeNull();
		server.on = false;
	});

	it.each([
		['ahead', {}, null],
		['unpublished', { live: null }, null],
		['current', { live: A }, 'The preview is live'],
		['syncing', { sync: 'syncing' }, 'The preview is updating'],
		['unreachable', { problem: 'offline' }, "App Toolchest doesn't answer."]
	] as const)('%s', async (want, over, blocked) => {
		const { view } = await show(state(over as Partial<DeployState>));
		expect(screen.getByTestId('deploy-chip').dataset.state).toBe(want);
		expect(screen.getByTestId('deploy-chip').title).toMatch(/^game on App Toolchest\n\S/);
		if (blocked) {
			expect(publish().disabled).toBe(true);
			expect(publish().title).toBe(blocked);
		} else expect(publish().disabled).toBe(false);
		view.unmount();
	});

	it("can't publish from a read-only session", async () => {
		await show(state(), { readOnly: true });
		expect(publish().disabled).toBe(true);
	});

	it('looks again when a turn ends, and not while nothing happens', async () => {
		vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval'] });
		try {
			rpc.deploy_state.mockResolvedValue(state());
			const { session } = await show(state());
			await vi.advanceTimersByTimeAsync(600_000);
			expect(rpc.deploy_state).toHaveBeenCalledTimes(1);
			session.busy = true;
			await tick();
			expect(rpc.deploy_state).toHaveBeenCalledTimes(1);
			rpc.deploy_state.mockResolvedValue(state({ sync: 'syncing' }));
			session.busy = false;
			await vi.advanceTimersByTimeAsync(10);
			expect(rpc.deploy_state).toHaveBeenCalledTimes(2);
			// A push on its way: followed until it is there.
			rpc.deploy_state.mockResolvedValue(state());
			await vi.advanceTimersByTimeAsync(3100);
			expect(rpc.deploy_state).toHaveBeenCalledTimes(3);
			await vi.advanceTimersByTimeAsync(600_000);
			expect(rpc.deploy_state).toHaveBeenCalledTimes(3);
		} finally {
			vi.useRealTimers();
		}
	});

	it('opens the sites and disconnects after a question', async () => {
		await show(state());
		await fireEvent.click(screen.getByTestId('deploy-chip'));
		await fireEvent.click(screen.getByRole('menuitem', { name: 'Open preview' }));
		expect(mocks.openInBrowser).toHaveBeenCalledWith('http://game-preview.localhost');
		await fireEvent.click(screen.getByTestId('deploy-chip'));
		await fireEvent.click(screen.getByRole('menuitem', { name: 'Open in App Toolchest' }));
		expect(mocks.openInBrowser).toHaveBeenLastCalledWith('http://localhost:8080/apps/game');
		await fireEvent.click(screen.getByTestId('deploy-chip'));
		await fireEvent.click(screen.getByRole('menuitem', { name: /Disconnect project/ }));
		screen.getByText(/The app stays in App Toolchest/);
		expect(rpc.deploy_target_forget).not.toHaveBeenCalled();
		rpc.deploy_target_forget.mockResolvedValue({ target: null, notice: null });
		rpc.deploy_state.mockResolvedValue(null);
		await fireEvent.click(screen.getByRole('button', { name: 'Disconnect' }));
		await waitFor(() => expect(screen.queryByTestId('deploy-chip')).toBeNull());
	});

	it('says why it could not reconnect', async () => {
		await show(state({ problem: 'no_grant' }));
		rpc.deploy_reconnect.mockRejectedValue(new Error('Haruspex may not use game.'));
		await fireEvent.click(screen.getByTestId('deploy-chip'));
		await fireEvent.click(screen.getByRole('menuitem', { name: 'Reconnect' }));
		await waitFor(() =>
			expect(mocks.showToast).toHaveBeenCalledWith(
				"Couldn't reconnect: Haruspex may not use game.",
				{ kind: 'error' }
			)
		);
	});

	it('publishes the commit it showed, and hands a failure to the agent unsent', async () => {
		const { session } = await show(state({ unpushed: 2 }));
		await fireEvent.click(publish());
		const dialog = await screen.findByRole('dialog');
		expect(dialog.textContent).toContain('aaaaaaaaaa');
		expect(dialog.textContent).toContain('bbbbbbbbbb');
		expect(dialog.textContent).toContain('2 commits on main not on the preview');
		// Something newer arrives while the dialog is open.
		rpc.deploy_state.mockResolvedValue(state({ preview: { id: 'c'.repeat(40), subject: null } }));
		rpc.deploy_publish.mockResolvedValue({
			outcome: 'failed',
			error: 'The build failed.',
			logTail: 'oops'
		});
		window.dispatchEvent(new Event('focus'));
		await tick();
		await fireEvent.click(
			screen.getAllByRole('button', { name: 'Publish' }).find((b) => dialog.contains(b))!
		);
		expect(rpc.deploy_publish.mock.calls[0][0]).toMatchObject({ commit: A.id });
		expect((await screen.findByRole('alert')).textContent).toContain('The build failed.');
		expect(screen.getByTestId('publish-log').textContent).toContain('oops');
		await fireEvent.click(screen.getByRole('button', { name: 'Ask the agent to fix it' }));
		expect(session.addToDraft).toHaveBeenCalledWith(expect.stringContaining('oops'));
		expect(screen.queryByRole('dialog')).toBeNull();
		expect(publish().textContent).toContain('Publish');
	});

	it('does not open for a preview that changed state meanwhile', async () => {
		await show(state());
		rpc.deploy_state.mockResolvedValue(state({ sync: 'syncing' }));
		await fireEvent.click(publish());
		await waitFor(() => expect(mocks.showToast).toHaveBeenCalledWith('The preview is updating'));
		expect(screen.queryByRole('dialog')).toBeNull();
	});

	const openPush = async () => {
		await fireEvent.click(screen.getByTestId('deploy-chip'));
		await fireEvent.click(screen.getByRole('menuitem', { name: 'Push…' }));
		return screen.findByRole('dialog');
	};
	const pushButton = () => screen.getByRole<HTMLButtonElement>('button', { name: 'Push' });

	it('offers a push only when there is something to push', async () => {
		const { view } = await show(state());
		await fireEvent.click(screen.getByTestId('deploy-chip'));
		expect(screen.queryByRole('menuitem', { name: 'Push…' })).toBeNull();
		view.unmount();
		await show(state({ uncommitted: 1 }), { readOnly: true });
		await fireEvent.click(screen.getByTestId('deploy-chip'));
		expect(screen.queryByRole('menuitem', { name: 'Push…' })).toBeNull();
	});

	it('pushes the picked files with a message, never a refused one', async () => {
		await show(state({ uncommitted: 3 }));
		rpc.deploy_changes.mockResolvedValue({
			files: [
				{ path: '.env', refused: 'looks like a secret' },
				{ path: 'a.ts', refused: null },
				{ path: 'b.ts', refused: null }
			],
			blocked: null
		});
		await openPush();
		const box = await screen.findByRole<HTMLInputElement>('checkbox', { name: /\.env/ });
		expect([box.checked, box.disabled]).toEqual([false, true]);
		await fireEvent.click(screen.getByRole('checkbox', { name: 'b.ts' }));
		expect(pushButton().disabled).toBe(true);
		await fireEvent.input(screen.getByRole('textbox', { name: 'Commit message' }), {
			target: { value: ' Add a ' }
		});
		rpc.deploy_push.mockResolvedValue({
			outcome: 'failed',
			commit: A,
			new: true,
			question: null,
			error: 'npm ci failed',
			logTail: 'ERR'
		});
		await fireEvent.click(pushButton());
		expect(rpc.deploy_push).toHaveBeenCalledWith({
			sessionId: 's1',
			message: 'Add a',
			files: ['a.ts']
		});
		expect((await screen.findByRole('alert')).textContent).toContain('npm ci failed');
		expect(screen.getByTestId('push-log').textContent).toBe('ERR');
	});

	it('names no files when all of them go', async () => {
		await show(state({ uncommitted: 1 }));
		rpc.deploy_changes.mockResolvedValue({
			files: [{ path: 'a.ts', refused: null }],
			blocked: null
		});
		await openPush();
		await fireEvent.input(await screen.findByRole('textbox', { name: 'Commit message' }), {
			target: { value: 'm' }
		});
		rpc.deploy_push.mockReturnValue(new Promise(() => {}));
		await fireEvent.click(pushButton());
		expect(rpc.deploy_push.mock.calls[0][0].files).toBeUndefined();
	});

	it('pushes commits alone, and asks before one that reaches live data', async () => {
		await show(state({ unpushed: 2 }));
		rpc.deploy_changes.mockResolvedValue({ files: [], blocked: null });
		const dialog = await openPush();
		await waitFor(() => expect(dialog.textContent).toContain('2 commits on main'));
		expect(screen.queryByRole('textbox')).toBeNull();
		const asked = { commit: B, new: true, error: null, logTail: null };
		rpc.deploy_push.mockResolvedValueOnce({ ...asked, outcome: 'ask', question: 'changes data' });
		await fireEvent.click(pushButton());
		await waitFor(() => expect(dialog.textContent).toContain('This push changes data.'));
		rpc.deploy_push.mockResolvedValueOnce({ ...asked, outcome: 'done', question: null });
		await fireEvent.click(screen.getByRole('button', { name: 'Push anyway' }));
		expect(rpc.deploy_push).toHaveBeenLastCalledWith({ sessionId: 's1', agreed: B.id });
		await waitFor(() => expect(dialog.textContent).toContain('The preview has it.'));
	});

	it("says why changes can't be pushed from here", async () => {
		await show(state({ uncommitted: 1 }));
		rpc.deploy_changes.mockResolvedValue({
			files: [{ path: 'a.ts', refused: null }],
			blocked: 'This folder is on the branch feature.'
		});
		await openPush();
		expect((await screen.findByRole('alert')).textContent).toContain('branch feature');
		expect(pushButton().disabled).toBe(true);
	});
});
