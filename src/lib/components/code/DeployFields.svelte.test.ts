import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';

const at = vi.hoisted(() => ({
	state: 'ready',
	detail: null as string | null,
	checking: false,
	/** Not an admin of a server with users, but let deploy. */
	held: false,
	checkAppToolchest: vi.fn(async () => {})
}));
vi.mock('#lib/stores/appToolchest.svelte.ts', () => ({
	appToolchest: () => ({ state: at.state, detail: at.detail, checking: at.checking }),
	checkAppToolchest: at.checkAppToolchest,
	mayConnectAppToolchest: () => !at.held
}));
const rpc = vi.hoisted(() => ({ deploy_templates: vi.fn(), deploy_apps: vi.fn() }));
vi.mock('#lib/ipc/rpc.ts', () => ({ rpc }));
const openSettings = vi.hoisted(() => vi.fn());
vi.mock('#lib/stores/settingsNav.svelte.ts', () => ({ openSettings }));

import DeployFields from './DeployFields.svelte';

const TEMPLATES = [
	{ id: 'web-pocketbase', title: 'Web + PocketBase', description: 'With accounts.' },
	{ id: 'static', title: 'Static', description: 'No backend.' },
	{ id: 'next-year', title: 'Next year', description: '' }
];

function show(over: Record<string, unknown> = {}) {
	const props = $state({
		project: 'My Game',
		choice: 'app_toolchest' as 'nowhere' | 'app_toolchest' | 'open_app',
		order: null as { app: string; template: string; open?: true } | null,
		lastTemplate: '',
		fixed: false,
		onleave: vi.fn(),
		onenter: vi.fn(),
		...over
	});
	render(DeployFields, { props });
	return props;
}
const appName = () => screen.findByLabelText<HTMLInputElement>('App name');

beforeEach(() => {
	vi.clearAllMocks();
	Object.assign(at, { state: 'ready', detail: null, checking: false, held: false });
	rpc.deploy_templates.mockResolvedValue(TEMPLATES);
	rpc.deploy_apps.mockResolvedValue({ apps: ['game', 'notes'], limit: 5, used: 2 });
});

describe('DeployFields', () => {
	it('asks App Toolchest nothing until it is picked', async () => {
		show({ choice: 'nowhere' });
		expect(at.checkAppToolchest).not.toHaveBeenCalled();
		expect(rpc.deploy_templates).not.toHaveBeenCalled();
		await fireEvent.click(screen.getByLabelText('App Toolchest'));
		await appName();
		expect(at.checkAppToolchest).toHaveBeenCalledTimes(1);
	});

	it.each([
		['not_configured', "isn't connected"],
		['offline', "doesn't answer"],
		['sign_in', 'sign in'],
		['too_old', 'too old'],
		['cannot_create', 'may not create apps']
	])('%s: says why, and leads to the setting', async (state, why) => {
		at.state = state;
		const props = show();
		expect(screen.getByRole('status').textContent).toContain(why);
		expect(screen.queryByLabelText('App name')).toBeNull();
		await fireEvent.click(screen.getByRole('button', { name: 'Settings → Code → App Toolchest' }));
		expect(props.onleave).toHaveBeenCalled();
		expect(openSettings).toHaveBeenCalledWith('code', 'app-toolchest');
		expect(props.order).toBeNull();
	});

	it.each([
		['not_configured', "App Toolchest isn't connected. Ask an admin."],
		['offline', "App Toolchest doesn't answer. Ask an admin."],
		['sign_in', 'App Toolchest needs an admin to sign in. Ask an admin.'],
		['too_old', 'This App Toolchest is too old. Ask an admin.']
	])('%s: someone who cannot set it up is sent to an admin', (state, why) => {
		Object.assign(at, { state, held: true });
		show();
		expect(screen.getByRole('status').textContent?.replace(/\s+/g, ' ').trim()).toBe(why);
		expect(screen.queryByRole('button', { name: /Settings/ })).toBeNull();
	});

	it('says when someone has as many apps as they may, and how many count', async () => {
		at.held = true;
		rpc.deploy_apps.mockResolvedValue({ apps: ['game'], limit: 2, used: 2 });
		const props = show();
		await screen.findByText(/You have 2 of 2 apps\./);
		expect(screen.queryByLabelText('App name')).toBeNull();
		expect(props.order).toBeNull();
	});

	it('has no limit for someone below it, or for an admin', async () => {
		at.held = true;
		show();
		await appName();
		expect(screen.queryByText(/of 5 apps/)).toBeNull();
	});

	it("opens one of the user's apps in place of making one", async () => {
		const onpick = vi.fn();
		const props = show({ onpick });
		await fireEvent.click(screen.getByLabelText('Open your app'));
		const select = await screen.findByLabelText<HTMLSelectElement>('App');
		expect([...select.options].map((o) => o.text)).toEqual(['Pick an app', 'game', 'notes']);
		expect(props.order).toBeNull();
		await fireEvent.change(select, { target: { value: 'notes' } });
		await waitFor(() => expect(props.order).toEqual({ app: 'notes', template: '', open: true }));
		expect(onpick).toHaveBeenCalledWith('notes');
	});

	it('opens an app where none can be made, and says when there is none', async () => {
		at.state = 'cannot_create';
		rpc.deploy_apps.mockResolvedValue({ apps: [], limit: null, used: 0 });
		show({ choice: 'open_app' });
		await screen.findByText('You have no apps yet.');
	});

	it('does not offer it for a project that is there', () => {
		show({ existing: true });
		expect(screen.queryByLabelText('Open your app')).toBeNull();
	});

	it('says that it is looking', () => {
		Object.assign(at, { state: 'not_configured', checking: true });
		show();
		expect(screen.getByRole('status').textContent).toContain('Looking for');
	});

	it("lists the server's templates, the last used first picked", async () => {
		const props = show({ lastTemplate: 'static' });
		const select = await screen.findByLabelText<HTMLSelectElement>('Template');
		expect([...select.options].map((o) => o.text)).toEqual([
			'Web + PocketBase',
			'Static',
			'Next year'
		]);
		expect(screen.getByText('No backend.')).toBeTruthy();
		await waitFor(() => expect(props.order).toEqual({ app: 'my-game', template: 'static' }));
		await fireEvent.change(select, { target: { value: 'next-year' } });
		await waitFor(() => expect(props.order?.template).toBe('next-year'));
	});

	it('starts from the first template when the last used is gone, and shows a single one as text', async () => {
		rpc.deploy_templates.mockResolvedValue([TEMPLATES[1]]);
		const props = show({ lastTemplate: 'gone' });
		expect(await screen.findByText('Static')).toBeTruthy();
		expect(screen.queryByRole('combobox')).toBeNull();
		await waitFor(() => expect(props.order?.template).toBe('static'));
	});

	it('says why the templates did not come', async () => {
		rpc.deploy_templates.mockRejectedValue(new Error('It went away.'));
		const props = show();
		expect((await screen.findByRole('alert')).textContent).toBe('It went away.');
		expect(props.order).toBeNull();
	});

	it("follows the project's name until the app's is typed", async () => {
		const props = show();
		const input = await appName();
		expect(input.value).toBe('my-game');
		props.project = 'Other';
		await waitFor(() => expect(input.value).toBe('other'));
		await fireEvent.input(input, { target: { value: 'mine' } });
		props.project = 'Third';
		await waitFor(() => expect(props.order?.app).toBe('mine'));
		// Emptied: the project's again.
		await fireEvent.input(input, { target: { value: '' } });
		await waitFor(() => expect(input.value).toBe('third'));
		await fireEvent.keyDown(input, { key: 'Enter' });
		expect(props.onenter).toHaveBeenCalled();
	});

	it('refuses a name the server would, but not before there is one', async () => {
		const props = show({ project: '' });
		const input = await appName();
		expect(input.getAttribute('aria-invalid')).toBe('false');
		await fireEvent.input(input, { target: { value: 'My_Game' } });
		expect(await screen.findByText(/Use lowercase letters/)).toBeTruthy();
		expect(props.order).toBeNull();
	});

	it('changes nothing once the app is made', async () => {
		show({ fixed: true });
		expect((await appName()).disabled).toBe(true);
		expect(screen.getByLabelText<HTMLSelectElement>('Template').disabled).toBe(true);
		expect(screen.getByRole('group', { name: 'Deploy to' }).matches(':disabled')).toBe(true);
	});
});
