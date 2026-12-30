import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';

vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn() }));
const git = vi.hoisted(() => ({ gitStatus: vi.fn(async (): Promise<unknown> => null) }));
vi.mock('#lib/code/git.ts', () => git);
const store = vi.hoisted(() => ({
	newSession: vi.fn(async (root: string) => ({ root, wslDistro: null }))
}));
vi.mock('#lib/stores/code.svelte.ts', () => store);
const settings = vi.hoisted(() => ({
	values: { codeLastRoot: '/work', codeLastWslDistro: '', codeNewWorktree: false } as Record<
		string,
		unknown
	>,
	getSettings: vi.fn(() => settings.values),
	updateSettings: vi.fn()
}));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		getSettings: settings.getSettings,
		updateSettings: settings.updateSettings
	})
);
const db = vi.hoisted(() => ({
	createCodeProject: vi.fn(
		async (parent: { root: string; wslDistro: string | null }, name: string) => ({
			root: `${parent.root}/${name.trim()}`,
			wslDistro: parent.wslDistro,
			notice: null as string | null
		})
	),
	folderExists: vi.fn(async () => true),
	resolveCodeFolder: vi.fn(),
	wslDistros: vi.fn(async () => [])
}));
vi.mock('#lib/code/db.ts', () => db);
const pickFolder = vi.hoisted(() => vi.fn(async (): Promise<string | null> => null));
vi.mock('#lib/ipc/pickFolder.svelte.ts', () => ({ pickFolder }));
const showToast = vi.hoisted(() => vi.fn());
vi.mock('#lib/stores/toasts.svelte.ts', () => ({ showToast }));

// Another computer, connected, with two sessions in one folder and one in another.
const peers = vi.hoisted(() => ({
	list: [] as unknown[],
	startRemoteSession: vi.fn(async () => ({}))
}));
vi.mock('#lib/peers/store.svelte.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/peers/store.svelte.ts')>()),
	peerViews: () => peers.list
}));
vi.mock('#lib/peers/remoteCodeSession.svelte.ts', () => ({
	startRemoteSession: peers.startRemoteSession
}));

const at = vi.hoisted(() => ({ allowed: true, server: null as { id: string } | null }));
vi.mock('#lib/stores/appToolchest.svelte.ts', () => ({
	mayDeploy: () => at.allowed,
	deployOffered: () => at.allowed && !!at.server,
	mayConnectAppToolchest: () => true,
	appToolchest: () => ({ state: at.server ? 'ready' : 'not_configured', checking: false }),
	checkAppToolchest: vi.fn(async () => {})
}));
const rpc = vi.hoisted(() => ({
	deploy_templates: vi.fn(async () => [
		{ id: 'static', title: 'Static', description: '', supports_empty: true }
	]),
	deploy_apps: vi.fn(async () => ({ apps: ['notes'], limit: null, used: 0 })),
	deploy_folder: vi.fn(async (): Promise<unknown> => ({
		repository: true,
		target: null,
		remote: null,
		branch: 'trunk',
		defaultBranch: null,
		branches: ['trunk']
	})),
	deploy_provision_start: vi.fn(),
	deploy_provision_retry: vi.fn(),
	deploy_provision_cancel: vi.fn(async () => {})
}));
vi.mock('#lib/ipc/rpc.ts', () => ({ rpc }));
vi.mock('#lib/stores/coreEventBridge.svelte.ts', () => ({
	registerCoreEventListener: () => () => {}
}));

import NewSessionDialog from './NewSessionDialog.svelte';

function desk() {
	return {
		id: 'desk',
		config: { name: 'desk-pc' },
		online: true,
		client: {
			lean: false,
			sessions: [
				{ id: 's1', root: '/srv/api', updatedAt: 5 },
				{ id: 's2', root: '/srv/web', updatedAt: 9 },
				{ id: 's3', root: '/srv/api', updatedAt: 7 }
			],
			op: vi.fn(async () => ['Ubuntu'])
		}
	};
}

beforeEach(() => {
	vi.clearAllMocks();
	peers.list = [];
	Object.assign(at, { allowed: true, server: null });
	// clearAllMocks keeps the repository a worktree test set up.
	git.gitStatus.mockResolvedValue(null);
	settings.updateSettings.mockReset();
	settings.values = { codeLastRoot: '/work', codeLastWslDistro: '', codeNewWorktree: false };
});

describe('NewSessionDialog', () => {
	it('offers no worktree outside a git repository', async () => {
		render(NewSessionDialog, { open: true, onclose: vi.fn() });
		await waitFor(() => expect(git.gitStatus).toHaveBeenCalledWith('/work', null));
		expect(screen.queryByLabelText('Work in a new worktree')).toBeNull();
		await fireEvent.click(screen.getByRole('button', { name: 'Start session' }));
		expect(store.newSession).toHaveBeenCalledWith('/work', { wslDistro: null, worktree: false });
		// The remembered choice is left alone when it wasn't offered.
		expect(settings.updateSettings).toHaveBeenCalledWith({
			codeLastRoot: '/work',
			codeLastWslDistro: ''
		});
	});

	it('starts in a worktree when ticked, and remembers the choice and the repository', async () => {
		git.gitStatus.mockResolvedValue({ branch: 'main' });
		store.newSession.mockResolvedValueOnce({
			root: '/work-worktrees/session',
			wslDistro: null
		});
		render(NewSessionDialog, { open: true, onclose: vi.fn() });
		const box = (await screen.findByLabelText('Work in a new worktree')) as HTMLInputElement;
		expect(box.checked).toBe(false);
		await fireEvent.click(box);
		await fireEvent.click(screen.getByRole('button', { name: 'Start session' }));
		expect(store.newSession).toHaveBeenCalledWith('/work', { wslDistro: null, worktree: true });
		expect(settings.updateSettings).toHaveBeenCalledWith({
			codeLastRoot: '/work',
			codeLastWslDistro: '',
			codeNewWorktree: true
		});
	});

	it('gives an existing folder its app before the session, once', async () => {
		at.server = { id: 'mcp-1' };
		const onclose = vi.fn();
		const addToDraft = vi.fn();
		render(NewSessionDialog, { open: true, onclose });
		const start = () => screen.getByRole<HTMLButtonElement>('button', { name: 'Start session' });
		expect(start().disabled).toBe(false);
		await fireEvent.click(screen.getByLabelText('App Toolchest'));
		await waitFor(() => expect(start().disabled).toBe(true));
		await waitFor(() => expect(start().disabled).toBe(false));
		rpc.deploy_provision_start.mockResolvedValueOnce({
			outcome: 'done',
			step: null,
			error: null,
			appMade: true,
			root: '/work',
			wslDistro: null,
			target: null
		});
		store.newSession.mockRejectedValueOnce(new Error('Too many sessions.'));
		await fireEvent.click(start());
		expect((await screen.findByRole('alert')).textContent).toContain('Too many sessions.');
		expect(rpc.deploy_provision_start).toHaveBeenCalledWith(
			expect.objectContaining({ app: 'work', folder: '/work', branch: 'trunk' })
		);
		store.newSession.mockResolvedValueOnce({ root: '/work', wslDistro: null, addToDraft } as never);
		await fireEvent.click(start());
		await waitFor(() => expect(onclose).toHaveBeenCalled());
		expect(rpc.deploy_provision_start).toHaveBeenCalledTimes(1);
		expect(addToDraft).toHaveBeenCalledWith(expect.stringContaining('push it to the preview'));
		// Where new projects go is not changed by it.
		expect(settings.updateSettings).toHaveBeenCalledWith({
			codeLastRoot: '/work',
			codeLastWslDistro: ''
		});
	});

	it('starts ticked when the last session used a worktree', async () => {
		git.gitStatus.mockResolvedValue({ branch: 'main' });
		settings.values = { ...settings.values, codeNewWorktree: true };
		render(NewSessionDialog, { open: true, onclose: vi.fn() });
		const box = (await screen.findByLabelText('Work in a new worktree')) as HTMLInputElement;
		expect(box.checked).toBe(true);
	});

	it('offers no Where without another computer to run on', () => {
		render(NewSessionDialog, { open: true, onclose: vi.fn() });
		expect(screen.queryByLabelText('Where')).toBeNull();
	});

	it('starts a session on another computer, from its recent folders', async () => {
		const peer = desk();
		peers.list = [peer];
		const onclose = vi.fn();
		render(NewSessionDialog, { open: true, onclose });
		await fireEvent.change(screen.getByLabelText('Where'), { target: { value: 'desk' } });
		const folder = (await screen.findByLabelText('Folder on desk-pc')) as HTMLInputElement;
		// Its most recent folder first, each once.
		expect(folder.value).toBe('/srv/web');
		const offered = [...document.querySelectorAll('#peer-recent-roots option')].map(
			(o) => (o as HTMLOptionElement).value
		);
		expect(offered).toEqual(['/srv/web', '/srv/api']);
		// Its WSL distros, from it.
		await screen.findByRole('option', { name: 'Ubuntu' });
		expect(peer.client.op).toHaveBeenCalledWith({ type: 'wsl.distros' });

		await fireEvent.input(folder, { target: { value: '/srv/api' } });
		await fireEvent.click(screen.getByLabelText('Work in a new worktree'));
		await fireEvent.click(screen.getByRole('button', { name: 'Start session' }));
		await waitFor(() => expect(onclose).toHaveBeenCalled());
		expect(peers.startRemoteSession).toHaveBeenCalledWith(peer, {
			root: '/srv/api',
			worktree: true,
			wslDistro: null
		});
		expect(store.newSession).not.toHaveBeenCalled();
	});

	describe('New project', () => {
		const start = () => screen.getByRole('button', { name: 'Start session' }) as HTMLButtonElement;
		const named = async (name: string) => {
			const input = (await screen.findByLabelText('Project name')) as HTMLInputElement;
			await fireEvent.input(input, { target: { value: name } });
			return input;
		};

		beforeEach(() => {
			settings.values = {
				...settings.values,
				codeProjectsFolder: '/projects',
				codeProjectsWslDistro: '',
				codeNewSessionMode: 'new'
			};
			settings.updateSettings.mockImplementation((patch: Record<string, unknown>) => {
				settings.values = { ...settings.values, ...patch };
			});
		});

		it('makes the project by name and starts in it on Enter', async () => {
			const onclose = vi.fn();
			render(NewSessionDialog, { open: true, onclose });
			const input = await named('game');
			await waitFor(() => expect(document.activeElement).toBe(input));
			expect(screen.getByText('/projects/game')).toBeTruthy();
			await fireEvent.keyDown(input, { key: 'Enter' });
			await waitFor(() => expect(onclose).toHaveBeenCalled());
			expect(db.createCodeProject).toHaveBeenCalledWith(
				{ root: '/projects', wslDistro: null },
				'game'
			);
			expect(store.newSession).toHaveBeenCalledWith('/projects/game', {
				wslDistro: null,
				worktree: false
			});
			expect(settings.updateSettings).toHaveBeenCalledWith({
				codeLastRoot: '/projects/game',
				codeLastWslDistro: ''
			});
			expect(showToast).not.toHaveBeenCalled();
		});

		it('switches modes, offers the worktree only for a folder, and remembers after a start', async () => {
			git.gitStatus.mockResolvedValue({ branch: 'main' });
			settings.values = { ...settings.values, codeNewSessionMode: 'existing' };
			render(NewSessionDialog, { open: true, onclose: vi.fn() });
			await screen.findByLabelText('Work in a new worktree');
			await fireEvent.click(screen.getByLabelText('New project'));
			expect(screen.queryByLabelText('Work in a new worktree')).toBeNull();
			expect(start().disabled).toBe(true);
			expect(settings.updateSettings).not.toHaveBeenCalled();
			await named('game');
			await fireEvent.click(start());
			await waitFor(() =>
				expect(settings.updateSettings).toHaveBeenCalledWith({
					codeLastRoot: '/projects/game',
					codeLastWslDistro: '',
					codeNewSessionMode: 'new'
				})
			);
		});

		it('asks for the projects folder first when none is set, and saves it', async () => {
			settings.values = { ...settings.values, codeProjectsFolder: '' };
			render(NewSessionDialog, { open: true, onclose: vi.fn() });
			expect(screen.queryByLabelText('Project name')).toBeNull();
			expect(start().disabled).toBe(true);
			pickFolder.mockResolvedValueOnce('/home/me/code');
			db.resolveCodeFolder.mockResolvedValue({ root: '/home/me/code', wslDistro: null });
			await fireEvent.click(screen.getByRole('button', { name: 'Choose projects folder…' }));
			await named('game');
			expect(screen.getByText('/home/me/code/game')).toBeTruthy();
			expect(settings.updateSettings).toHaveBeenCalledWith({
				codeProjectsFolder: '/home/me/code',
				codeProjectsWslDistro: ''
			});
		});

		it('says a name is taken and starts nothing', async () => {
			db.createCodeProject.mockRejectedValueOnce(new Error("'game' is already there"));
			const onclose = vi.fn();
			render(NewSessionDialog, { open: true, onclose });
			await named('game');
			await fireEvent.click(start());
			await screen.findByText("'game' is already there");
			expect(store.newSession).not.toHaveBeenCalled();
			expect(settings.updateSettings).not.toHaveBeenCalled();
			expect(onclose).not.toHaveBeenCalled();
		});

		it('uses the project it made when the session failed to start the first time', async () => {
			store.newSession.mockRejectedValueOnce(new Error('no database'));
			const onclose = vi.fn();
			render(NewSessionDialog, { open: true, onclose });
			await named('game');
			await fireEvent.click(start());
			await screen.findByText('no database');
			await fireEvent.click(start());
			await waitFor(() => expect(onclose).toHaveBeenCalled());
			expect(db.createCodeProject).toHaveBeenCalledTimes(1);
			expect(store.newSession).toHaveBeenCalledTimes(2);
		});

		it('passes on what the project lacks', async () => {
			db.createCodeProject.mockResolvedValueOnce({
				root: '/projects/game',
				wslDistro: null,
				notice: 'No git.'
			});
			render(NewSessionDialog, { open: true, onclose: vi.fn() });
			await named('game');
			await fireEvent.click(start());
			await waitFor(() => expect(showToast).toHaveBeenCalledWith('No git.'));
		});

		it('is not offered for another computer', async () => {
			peers.list = [desk()];
			render(NewSessionDialog, { open: true, onclose: vi.fn() });
			await screen.findByLabelText('New project');
			await fireEvent.change(screen.getByLabelText('Where'), { target: { value: 'desk' } });
			await screen.findByLabelText('Folder on desk-pc');
			expect(screen.queryByLabelText('New project')).toBeNull();
			expect(screen.queryByLabelText('Project name')).toBeNull();
		});

		describe('Deploy to', () => {
			const done = {
				outcome: 'done',
				step: null,
				error: null,
				appMade: true,
				root: '/projects/game',
				wslDistro: null,
				target: null
			};
			const failed = { ...done, outcome: 'failed', step: 'create', appMade: false, root: null };
			const pickApp = () => fireEvent.click(screen.getByLabelText('App Toolchest'));
			const startable = () => waitFor(() => expect(start().disabled).toBe(false));

			beforeEach(() => {
				at.server = { id: 'mcp-1' };
			});

			it('makes the app and starts in its project, and remembers the choice', async () => {
				rpc.deploy_provision_start.mockResolvedValueOnce(done);
				const onclose = vi.fn();
				render(NewSessionDialog, { open: true, onclose });
				await pickApp();
				await named('game');
				await startable();
				await fireEvent.click(start());
				await waitFor(() => expect(onclose).toHaveBeenCalled());
				expect(rpc.deploy_provision_start).toHaveBeenCalledWith(
					expect.objectContaining({
						app: 'game',
						template: 'static',
						folder: '/projects',
						wslDistro: null,
						name: 'game'
					})
				);
				expect(db.createCodeProject).not.toHaveBeenCalled();
				expect(store.newSession).toHaveBeenCalledWith('/projects/game', {
					wslDistro: null,
					worktree: false
				});
				expect(settings.updateSettings).toHaveBeenCalledWith({
					codeLastRoot: '/projects/game',
					codeLastWslDistro: '',
					codeLastDeploy: 'app_toolchest',
					codeLastTemplate: 'static'
				});
			});

			it('opens an app as a project called after it, and remembers no choice', async () => {
				rpc.deploy_provision_start.mockResolvedValueOnce({ ...done, root: '/projects/notes' });
				const onclose = vi.fn();
				render(NewSessionDialog, { open: true, onclose });
				await fireEvent.click(screen.getByLabelText('Open your app'));
				const app = await screen.findByLabelText('App');
				await fireEvent.change(app, { target: { value: 'notes' } });
				expect(screen.getByLabelText<HTMLInputElement>('Project name').value).toBe('notes');
				await startable();
				await fireEvent.click(start());
				await waitFor(() => expect(onclose).toHaveBeenCalled());
				expect(rpc.deploy_provision_start).toHaveBeenCalledWith(
					expect.objectContaining({ app: 'notes', name: 'notes', open: true })
				);
				expect(settings.updateSettings).toHaveBeenCalledWith({
					codeLastRoot: '/projects/notes',
					codeLastWslDistro: ''
				});
			});

			it('keeps a name that was typed, and says no app was made when opening fails', async () => {
				rpc.deploy_provision_start.mockResolvedValueOnce({
					...failed,
					step: 'connect',
					appMade: true,
					error: 'It went away.'
				});
				render(NewSessionDialog, { open: true, onclose: vi.fn() });
				await named('mine');
				await fireEvent.click(screen.getByLabelText('Open your app'));
				await fireEvent.change(await screen.findByLabelText('App'), {
					target: { value: 'notes' }
				});
				expect(screen.getByLabelText<HTMLInputElement>('Project name').value).toBe('mine');
				await startable();
				await fireEvent.click(start());
				const alert = await screen.findByRole('alert');
				expect(alert.textContent?.trim()).toBe('It went away.');
				// Another app can be picked instead.
				expect(screen.getByLabelText<HTMLSelectElement>('App').disabled).toBe(false);
				// Closing gives up the retry.
				await fireEvent.click(screen.getByRole('button', { name: 'Close' }));
				await waitFor(() => expect(rpc.deploy_provision_cancel).toHaveBeenCalled());
			});

			it('starts from the last choice only while there is one to deploy to', async () => {
				settings.values = { ...settings.values, codeLastDeploy: 'app_toolchest' };
				const { unmount } = render(NewSessionDialog, { open: true, onclose: vi.fn() });
				await screen.findByLabelText('App name');
				unmount();
				at.server = null;
				render(NewSessionDialog, { open: true, onclose: vi.fn() });
				await named('game');
				expect(screen.getByLabelText<HTMLInputElement>('Nowhere').checked).toBe(true);
				expect(start().disabled).toBe(false);
			});

			it('does not start while App Toolchest is not ready', async () => {
				at.server = null;
				render(NewSessionDialog, { open: true, onclose: vi.fn() });
				await named('game');
				await pickApp();
				await screen.findByText(/isn't connected/);
				expect(start().disabled).toBe(true);
				await fireEvent.click(screen.getByLabelText('Nowhere'));
				expect(start().disabled).toBe(false);
			});

			it('is not offered to someone who may not connect one', async () => {
				at.allowed = false;
				render(NewSessionDialog, { open: true, onclose: vi.fn() });
				await named('game');
				expect(screen.queryByText('Deploy to')).toBeNull();
			});

			it('says that a name is taken, keeps what was typed, and takes another', async () => {
				rpc.deploy_provision_start.mockResolvedValueOnce({ ...failed, error: 'game is taken.' });
				render(NewSessionDialog, { open: true, onclose: vi.fn() });
				await pickApp();
				await named('My Project');
				const app = await screen.findByLabelText<HTMLInputElement>('App name');
				await fireEvent.input(app, { target: { value: 'game' } });
				await startable();
				await fireEvent.click(start());
				expect((await screen.findByRole('alert')).textContent).toContain('game is taken.');
				expect(screen.queryByText(/was created in App Toolchest/)).toBeNull();
				expect(app.value).toBe('game');
				expect(app.disabled).toBe(false);
				await fireEvent.input(app, { target: { value: 'game-2' } });
				rpc.deploy_provision_start.mockResolvedValueOnce(done);
				await fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
				await waitFor(() => expect(store.newSession).toHaveBeenCalled());
				expect(rpc.deploy_provision_start).toHaveBeenLastCalledWith(
					expect.objectContaining({ app: 'game-2', name: 'My Project' })
				);
			});

			it('says that the app stays, goes on with it, and cleans up when closed', async () => {
				const half = { ...failed, step: 'connect', error: 'No answer.', appMade: true };
				rpc.deploy_provision_start.mockResolvedValueOnce(half);
				rpc.deploy_provision_retry.mockResolvedValueOnce(half);
				const onclose = vi.fn();
				render(NewSessionDialog, { open: true, onclose });
				await pickApp();
				const project = await named('game');
				await startable();
				await fireEvent.click(start());
				await screen.findByText(/The app game was created in App Toolchest\./);
				expect(project.disabled).toBe(true);
				await fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
				await waitFor(() => expect(rpc.deploy_provision_retry).toHaveBeenCalled());
				await fireEvent.click(await screen.findByRole('button', { name: 'Cancel' }));
				expect(onclose).toHaveBeenCalled();
				expect(rpc.deploy_provision_cancel).toHaveBeenCalled();
			});

			it('asks before closing stops it, and Cancel goes back to the form', async () => {
				let answer!: (v: unknown) => void;
				const later = () => new Promise((r) => (answer = r));
				rpc.deploy_provision_start.mockImplementationOnce(later);
				const onclose = vi.fn();
				render(NewSessionDialog, { open: true, onclose });
				await pickApp();
				await named('game');
				await startable();
				await fireEvent.click(start());
				await screen.findByTestId('deploy-step-create');
				await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
				answer({ ...failed, outcome: 'cancelled' });
				await startable();
				expect(onclose).not.toHaveBeenCalled();
				expect(screen.queryByRole('alert')).toBeNull();

				rpc.deploy_provision_start.mockImplementationOnce(later);
				await fireEvent.click(start());
				await screen.findByTestId('deploy-step-create');
				await fireEvent.keyDown(window, { key: 'Escape' });
				await screen.findByText('Stop creating game?');
				await fireEvent.keyDown(window, { key: 'Escape' });
				await waitFor(() => expect(screen.queryByText('Stop creating game?')).toBeNull());
				expect(onclose).not.toHaveBeenCalled();
				await fireEvent.keyDown(window, { key: 'Escape' });
				await fireEvent.click(await screen.findByRole('button', { name: /^Stop/ }));
				expect(onclose).toHaveBeenCalled();
				answer({ ...failed, outcome: 'cancelled' });
				await waitFor(() => expect(store.newSession).not.toHaveBeenCalled());
			});

			it('uses the project it made when the session failed to start', async () => {
				rpc.deploy_provision_start.mockResolvedValueOnce(done);
				store.newSession.mockRejectedValueOnce(new Error('no database'));
				const onclose = vi.fn();
				render(NewSessionDialog, { open: true, onclose });
				await pickApp();
				await named('game');
				await startable();
				await fireEvent.click(start());
				await screen.findByText('no database');
				await fireEvent.click(start());
				await waitFor(() => expect(onclose).toHaveBeenCalled());
				expect(rpc.deploy_provision_start).toHaveBeenCalledTimes(1);
			});
		});
	});
});
