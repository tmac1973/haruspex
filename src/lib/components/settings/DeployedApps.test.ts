import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';

const users = vi.hoisted(() => ({
	deployedApps: vi.fn(),
	giveApp: vi.fn(async () => {}),
	listUsers: vi.fn()
}));
vi.mock('#lib/owner/users.ts', () => users);
const settings = vi.hoisted(() => ({ updateSettings: vi.fn() }));
vi.mock('#lib/stores/settings.ts', () => ({
	getSettings: () => ({ deployMaxAppsPerUser: 5 }),
	updateSettings: settings.updateSettings
}));

import DeployedApps from './DeployedApps.svelte';

const user = (id: string, name: string, over = {}) => ({
	id,
	name,
	admin: false,
	mayDeploy: true,
	...over
});
const app = (name: string, over = {}) => ({
	app: name,
	appId: `id-${name}`,
	owner: null as string | null,
	status: 'running' as string | null,
	previewUrl: null,
	liveUrl: null as string | null,
	ending: false,
	...over
});
const row = async (name: string) => within((await screen.findByText(name)).closest('li')!);

beforeEach(() => {
	vi.clearAllMocks();
	users.listUsers.mockResolvedValue([
		user('u1', 'Ann', { admin: true, mayDeploy: false }),
		user('u2', 'bob'),
		user('u3', 'eve'),
		user('u4', 'kim', { mayDeploy: false })
	]);
	users.deployedApps.mockResolvedValue({
		apps: [app('game', { owner: 'u2', liveUrl: 'https://game.lan' }), app('site')],
		problem: null
	});
});

describe('DeployedApps', () => {
	it('lists each app with its owner, state and links', async () => {
		render(DeployedApps, { ready: true });
		const game = await row('game');
		game.getByText('bob');
		game.getByText('running');
		expect(game.getByRole('link', { name: 'Live' }).getAttribute('href')).toBe('https://game.lan');
		(await row('site')).getByText('Admins');
	});

	it('gives an app to the admins or to someone who may deploy', async () => {
		render(DeployedApps, { ready: true });
		await fireEvent.click((await row('game')).getByRole('button', { name: 'Give to…' }));
		screen.getByText('bob loses it at once. It stays online.');
		const to = screen.getByLabelText<HTMLSelectElement>('Give to');
		expect([...to.options].map((o) => o.text)).toEqual(['The admins', 'eve']);
		await fireEvent.change(to, { target: { value: 'u3' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Give' }));
		await waitFor(() => expect(users.giveApp).toHaveBeenCalledWith('id-game', 'u3'));

		await fireEvent.click((await row('game')).getByRole('button', { name: 'Give to…' }));
		await fireEvent.click(screen.getByRole('button', { name: 'Give' }));
		await waitFor(() => expect(users.giveApp).toHaveBeenLastCalledWith('id-game', null));

		// The admins have this one already.
		await fireEvent.click((await row('site')).getByRole('button', { name: 'Give to…' }));
		const people = screen.getByLabelText<HTMLSelectElement>('Give to');
		expect([...people.options].map((o) => o.text)).toEqual(['bob', 'eve']);
	});

	it('says why it was refused', async () => {
		users.giveApp.mockRejectedValueOnce(new Error('The app is gone.'));
		render(DeployedApps, { ready: true });
		await fireEvent.click((await row('game')).getByRole('button', { name: 'Give to…' }));
		await fireEvent.click(screen.getByRole('button', { name: 'Give' }));
		expect((await screen.findByRole('alert')).textContent).toBe('The app is gone.');
	});

	it('shows a token still to be replaced, until it is', async () => {
		vi.useFakeTimers({ shouldAdvanceTime: true });
		try {
			users.deployedApps.mockResolvedValueOnce({
				apps: [app('game', { owner: 'u3', status: null, ending: true })],
				problem: "App Toolchest doesn't answer."
			});
			render(DeployedApps, { ready: true });
			(await row('game')).getByText('Replacing its git token…');
			expect(screen.getByRole('alert').textContent).toContain("doesn't answer");
			await vi.advanceTimersByTimeAsync(5000);
			await waitFor(() => expect(screen.queryByText('Replacing its git token…')).toBeNull());
			expect(screen.queryByRole('alert')).toBeNull();
		} finally {
			vi.useRealTimers();
		}
	});

	it('looks again once App Toolchest is signed in, and leaves the reason to the section', async () => {
		users.deployedApps.mockResolvedValueOnce({
			apps: [],
			problem: "App Toolchest doesn't answer."
		});
		const { rerender } = render(DeployedApps, { ready: false });
		await waitFor(() => expect(users.deployedApps).toHaveBeenCalledTimes(1));
		expect(screen.queryByRole('alert')).toBeNull();
		await rerender({ ready: true });
		await row('game');
		expect(screen.queryByRole('alert')).toBeNull();
	});

	it('gives nobody an app that has no id', async () => {
		users.deployedApps.mockResolvedValue({ apps: [app('old', { appId: null })], problem: null });
		render(DeployedApps, { ready: true });
		expect((await row('old')).queryByRole('button')).toBeNull();
	});

	it('saves how many apps a person may have', async () => {
		render(DeployedApps, { ready: true });
		const limit = screen.getByLabelText('Apps per person');
		await fireEvent.input(limit, { target: { value: '0' } });
		await fireEvent.blur(limit);
		expect(settings.updateSettings).toHaveBeenCalledWith({ deployMaxAppsPerUser: 1 });
	});
});
