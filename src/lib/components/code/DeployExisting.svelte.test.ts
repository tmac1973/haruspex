import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';

vi.mock('#lib/stores/appToolchest.svelte.ts', () => ({
	mayConnectAppToolchest: () => true,
	appToolchest: () => ({ state: 'ready', detail: null, checking: false }),
	checkAppToolchest: vi.fn(async () => {})
}));
const rpc = vi.hoisted(() => ({
	deploy_templates: vi.fn(),
	deploy_folder: vi.fn(),
	deploy_repository_create: vi.fn(async () => {})
}));
vi.mock('#lib/ipc/rpc.ts', () => ({ rpc }));
vi.mock('#lib/stores/coreEventBridge.svelte.ts', () => ({
	registerCoreEventListener: () => () => {}
}));
vi.mock('#lib/stores/settingsNav.svelte.ts', () => ({ openSettings: vi.fn() }));

import DeployExisting from './DeployExisting.svelte';
import type { ExistingPlan } from '#lib/stores/deploy.svelte.ts';

const FOLDER = {
	repository: true,
	target: null,
	remote: null,
	branch: 'main',
	defaultBranch: 'main',
	branches: ['feature', 'main']
};

function show(folder: Record<string, unknown> = {}) {
	rpc.deploy_folder.mockResolvedValue({ ...FOLDER, ...folder });
	const props = $state({
		at: { root: '/work/My Site', wslDistro: null as string | null },
		choice: 'app_toolchest' as 'nowhere' | 'app_toolchest',
		plan: null as ExistingPlan | null,
		target: null as string | null,
		lastTemplate: '',
		fixed: false,
		onleave: vi.fn(),
		onenter: vi.fn()
	});
	render(DeployExisting, { props });
	return props;
}

beforeEach(() => {
	vi.clearAllMocks();
	rpc.deploy_templates.mockResolvedValue([
		{ id: 'old', title: 'Old', description: '', supports_empty: false },
		{ id: 'static', title: 'Static', description: '', supports_empty: true }
	]);
});

describe('DeployExisting', () => {
	it('offers only templates that take code, and names the app after the folder', async () => {
		const props = show({ branch: 'feature' });
		await waitFor(() =>
			expect(props.plan).toEqual({
				kind: 'make',
				app: 'my-site',
				template: 'static',
				branch: 'main'
			})
		);
		expect(screen.queryByText('Old')).toBeNull();
		expect(screen.queryByLabelText('Branch')).toBeNull();
	});

	it('says when the server takes no existing project', async () => {
		rpc.deploy_templates.mockResolvedValue([
			{ id: 'old', title: 'Old', description: '', supports_empty: false }
		]);
		const props = show();
		expect((await screen.findByRole('alert')).textContent).toContain('Update it first');
		expect(props.plan).toBeNull();
	});

	it('shows the app a project has, and no choice', async () => {
		const props = show({ target: { app: 'notes' } });
		const has = await screen.findByTestId('deploy-has-target');
		expect(has.textContent).toContain('Deploys to notes');
		expect(screen.queryByText('Deploy to')).toBeNull();
		expect(props).toMatchObject({ target: 'notes', plan: null });
	});

	it('asks for the branch when the main line has another name', async () => {
		const props = show({
			branch: 'trunk',
			defaultBranch: null,
			branches: ['next', 'trunk']
		});
		const branch = await screen.findByLabelText<HTMLSelectElement>('Branch');
		await waitFor(() => expect(branch.value).toBe('trunk'));
		await fireEvent.change(branch, { target: { value: 'next' } });
		await waitFor(() => expect(props.plan?.branch).toBe('next'));
	});

	it('makes a repository only when asked, and looks again', async () => {
		const props = show({ repository: false, branch: null, defaultBranch: null, branches: [] });
		const make = await screen.findByRole('button', { name: 'Create a git repository here' });
		expect(props.plan).toBeNull();
		expect(rpc.deploy_repository_create).not.toHaveBeenCalled();
		rpc.deploy_folder.mockResolvedValue({ ...FOLDER, defaultBranch: null, branches: [] });
		await fireEvent.click(make);
		await waitFor(() => expect(props.plan).toMatchObject({ kind: 'make', branch: 'main' }));
		expect(rpc.deploy_repository_create).toHaveBeenCalledWith({
			folder: '/work/My Site',
			wslDistro: null
		});
	});

	it('takes an older remote over only with a yes', async () => {
		const props = show({ remote: { app: 'notes' } });
		const yes = await screen.findByRole('checkbox', { name: /Use the app notes/ });
		expect(props.plan).toBeNull();
		await fireEvent.click(yes);
		await waitFor(() =>
			expect(props.plan).toEqual({ kind: 'adopt', app: 'notes', branch: 'main' })
		);
	});

	it('stops at a remote that goes elsewhere', async () => {
		const props = show({ remote: { app: null } });
		expect((await screen.findByRole('alert')).textContent).toContain('Rename that remote first');
		expect(props.plan).toBeNull();
	});

	it('looks at another folder afresh', async () => {
		const props = show({ remote: { app: 'notes' } });
		await fireEvent.click(await screen.findByRole('checkbox', { name: /Use the app/ }));
		await waitFor(() => expect(props.plan).not.toBeNull());
		rpc.deploy_folder.mockRejectedValue(new Error("Git isn't installed."));
		props.at = { root: '/other', wslDistro: 'Ubuntu' };
		await waitFor(() => expect(props.plan).toBeNull());
		expect((await screen.findByRole('alert')).textContent).toContain("Git isn't installed");
		expect(rpc.deploy_folder).toHaveBeenLastCalledWith({ folder: '/other', wslDistro: 'Ubuntu' });
	});
});
