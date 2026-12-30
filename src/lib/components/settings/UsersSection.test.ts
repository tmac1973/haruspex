import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/svelte';

/** App Toolchest: whether it is connected, and whose its apps are. */
const at = vi.hoisted(() => ({ connected: false, owners: [] as (string | null)[] }));

// A server's users as haruspex-server keeps them, with its rules.
const backend = vi.hoisted(() => {
	type U = {
		id: string;
		name: string;
		admin: boolean;
		shell: string;
		workspaceRoots: string[];
		mayDeploy: boolean;
		hostLogin?: string;
		createdAt: number;
	};
	let users: U[] = [];
	const calls: { cmd: string; args: Record<string, unknown> }[] = [];
	return {
		calls,
		reset(initial: U[] = []) {
			users = initial;
			calls.length = 0;
		},
		handle(cmd: string, args: Record<string, unknown> = {}): unknown {
			calls.push({ cmd, args });
			switch (cmd) {
				case 'users_list':
					return users;
				case 'user_add': {
					const user = {
						id: `u${users.length + 1}`,
						name: args.name as string,
						admin: (args.admin as boolean) || users.length === 0,
						shell: 'off',
						workspaceRoots: [],
						mayDeploy: false,
						createdAt: 1
					};
					users = [...users, user];
					return user;
				}
				case 'user_set_admin': {
					const others = users.filter((u) => u.admin && u.id !== args.id);
					if (!args.admin && others.length === 0) {
						throw new Error('A server with users needs at least one admin');
					}
					users = users.map((u) => (u.id === args.id ? { ...u, admin: args.admin as boolean } : u));
					return users.find((u) => u.id === args.id);
				}
				case 'user_set_password':
					return null;
				case 'users_shell_options':
					return { sandboxed: true, hostAccount: false };
				case 'user_set_shell':
					users = users.map((u) =>
						u.id === args.id
							? {
									...u,
									shell: args.shell as string,
									hostLogin: (args.hostLogin as string | undefined) ?? u.hostLogin
								}
							: u
					);
					return users.find((u) => u.id === args.id);
				case 'user_set_deploy':
					users = users.map((u) =>
						u.id === args.id ? { ...u, mayDeploy: args.mayDeploy as boolean } : u
					);
					return users.find((u) => u.id === args.id);
				case 'deployed_apps':
					return { apps: at.owners.map((owner, i) => ({ app: `app-${i}`, owner })), problem: null };
				case 'user_set_folders':
					users = users.map((u) =>
						u.id === args.id ? { ...u, workspaceRoots: args.folders as string[] } : u
					);
					return users.find((u) => u.id === args.id);
				case 'user_remove':
					users = users.filter((u) => u.id !== args.id);
					return args.deleteData ? { folder: true, secrets: 2 } : null;
				default:
					return null;
			}
		}
	};
});

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore(
		{},
		(cmd: string, args?: Record<string, unknown>) => backend.handle(cmd, args)
	)
);

vi.mock('#lib/stores/appToolchest.svelte.ts', () => ({
	appToolchestServer: () => (at.connected ? { id: 'at' } : null)
}));

import UsersSection from './UsersSection.svelte';

const ann = {
	id: 'u1',
	name: 'Ann',
	admin: true,
	shell: 'off',
	workspaceRoots: [],
	mayDeploy: false,
	createdAt: 1
};
const bob = { ...ann, id: 'u2', name: 'bob', admin: false };

beforeEach(() => {
	backend.reset();
	Object.assign(at, { connected: false, owners: [] });
});

describe('Settings → Users', () => {
	it('says the first user turns sign-in on', async () => {
		render(UsersSection);
		await screen.findByText('Adding a user turns on sign-in for everyone.');
		await fireEvent.click(screen.getByRole('button', { name: 'Add a user…' }));
		// The first user is always an admin.
		const admin = screen.getByLabelText('Admin') as HTMLInputElement;
		expect(admin.checked).toBe(true);
		expect(admin.disabled).toBe(true);
	});

	it('adds a user, who needs a long enough password', async () => {
		backend.reset([ann]);
		render(UsersSection);
		await fireEvent.click(await screen.findByRole('button', { name: 'Add a user…' }));
		await fireEvent.input(screen.getByLabelText('Name'), { target: { value: ' bob ' } });
		await fireEvent.input(screen.getByLabelText('Password'), { target: { value: 'short' } });
		const add = screen.getByRole('button', { name: 'Add user' }) as HTMLButtonElement;
		expect(add.disabled).toBe(true);
		await fireEvent.input(screen.getByLabelText('Password'), {
			target: { value: 'long enough' }
		});
		await fireEvent.click(add);

		await screen.findByText('Added bob.');
		screen.getByText('bob');
		expect(backend.calls.find((c) => c.cmd === 'user_add')?.args).toEqual({
			name: 'bob',
			password: 'long enough',
			admin: false
		});
	});

	it("shows the server's refusal to demote the last admin, and leaves the box ticked", async () => {
		backend.reset([ann]);
		render(UsersSection);
		const box = (await screen.findByLabelText('Admin')) as HTMLInputElement;
		await fireEvent.click(box);
		await screen.findByRole('alert');
		screen.getByText(/at least one admin/);
		await waitFor(() => expect(box.checked).toBe(true));
	});

	it('removes a user after asking', async () => {
		backend.reset([ann, { ...ann, id: 'u2', name: 'bob', admin: false }]);
		render(UsersSection);
		const removes = await screen.findAllByRole('button', { name: 'Remove' });
		await fireEvent.click(removes[1]);
		await screen.findByText('Remove bob?');
		const dialog = screen.getByRole('dialog');
		await fireEvent.click(
			Array.from(dialog.querySelectorAll('button')).find((b) => b.textContent?.trim() === 'Remove')!
		);
		await waitFor(() => expect(screen.queryByText('bob')).toBeNull());
		expect(
			backend.calls.some(
				(c) => c.cmd === 'user_remove' && c.args.id === 'u2' && c.args.deleteData === false
			)
		).toBe(true);
	});

	it('deletes their data too when asked', async () => {
		backend.reset([ann, { ...ann, id: 'u2', name: 'bob', admin: false }]);
		render(UsersSection);
		const removes = await screen.findAllByRole('button', { name: 'Remove' });
		await fireEvent.click(removes[1]);
		await fireEvent.click(await screen.findByLabelText('Delete their data too'));
		const dialog = screen.getByRole('dialog');
		await fireEvent.click(
			Array.from(dialog.querySelectorAll('button')).find(
				(b) => b.textContent?.trim() === 'Remove and delete'
			)!
		);
		await screen.findByText('Removed bob and deleted their data.');
		expect(
			backend.calls.some(
				(c) => c.cmd === 'user_remove' && c.args.id === 'u2' && c.args.deleteData === true
			)
		).toBe(true);
	});

	it('lets a user deploy once App Toolchest is connected', async () => {
		backend.reset([ann, bob]);
		const { unmount } = render(UsersSection);
		await screen.findByText('bob');
		expect(screen.queryByLabelText('May deploy')).toBeNull();
		unmount();

		at.connected = true;
		render(UsersSection);
		// Admins may anyway: only bob has the box.
		const box = await screen.findByLabelText<HTMLInputElement>('May deploy');
		expect(box.checked).toBe(false);
		await fireEvent.click(box);
		await waitFor(() => expect(box.checked).toBe(true));
		// He has no apps, so nothing is asked.
		await waitFor(() => expect(box.disabled).toBe(false));
		await fireEvent.click(box);
		await waitFor(() => expect(box.checked).toBe(false));
		const sent = backend.calls.filter((c) => c.cmd === 'user_set_deploy');
		expect(sent.map((c) => c.args)).toEqual([
			{ id: 'u2', mayDeploy: true },
			{ id: 'u2', mayDeploy: false }
		]);
	});

	it('asks before someone loses their apps, and says how many stay', async () => {
		Object.assign(at, { connected: true, owners: ['u2', null, 'u2'] });
		backend.reset([ann, { ...bob, mayDeploy: true }]);
		render(UsersSection);
		const box = await screen.findByLabelText<HTMLInputElement>('May deploy');
		await waitFor(() => expect(backend.calls.some((c) => c.cmd === 'deployed_apps')).toBe(true));
		await fireEvent.click(box);
		await screen.findByText('Stop bob from deploying?');
		screen.getByText(/Their 2 apps stay online and go to the admins\. Allowing it again/);
		expect(box.checked).toBe(true);
		await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
		expect(backend.calls.some((c) => c.cmd === 'user_set_deploy')).toBe(false);

		await fireEvent.click(box);
		await fireEvent.click(await screen.findByRole('button', { name: 'Stop' }));
		await waitFor(() => expect(box.checked).toBe(false));

		await fireEvent.click(screen.getAllByRole('button', { name: 'Remove' })[1]);
		await screen.findByText(/devices revoked\. Their 2 apps stay online/);
		expect(screen.getByLabelText('Delete their data too').closest('label')?.title).toContain(
			'their apps on App Toolchest stay'
		);
	});

	it('gives a user a new password', async () => {
		backend.reset([ann]);
		render(UsersSection);
		await fireEvent.click(await screen.findByRole('button', { name: 'New password…' }));
		await fireEvent.input(screen.getByLabelText('New password for Ann'), {
			target: { value: 'fresh password' }
		});
		await fireEvent.click(screen.getByRole('button', { name: 'Save' }));
		await screen.findByText('New password for Ann. Their browsers are signed out.');
		expect(backend.calls.find((c) => c.cmd === 'user_set_password')?.args).toEqual({
			id: 'u1',
			password: 'fresh password'
		});
	});

	it("edits the folders of a user who isn't an admin, one per line", async () => {
		backend.reset([
			ann,
			{ ...ann, id: 'u2', name: 'bob', admin: false, workspaceRoots: ['/srv/a'] }
		]);
		render(UsersSection);
		// An admin works anywhere: only bob has the button.
		const buttons = await screen.findAllByRole('button', { name: 'Folders…' });
		expect(buttons).toHaveLength(1);
		await fireEvent.click(buttons[0]);
		const box = screen.getByLabelText('More folders for bob') as HTMLTextAreaElement;
		expect(box.value).toBe('/srv/a');
		await fireEvent.input(box, { target: { value: '/srv/a\n\n /srv/b \n' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Save' }));
		await screen.findByText("Saved bob's folders.");
		expect(backend.calls.find((c) => c.cmd === 'user_set_folders')?.args).toEqual({
			id: 'u2',
			folders: ['/srv/a', '/srv/b']
		});
	});

	it("sets the shell of a user who isn't an admin, asking a host account for its login", async () => {
		backend.reset([ann, { ...ann, id: 'u2', name: 'Bob', admin: false }]);
		render(UsersSection);
		// An admin's terminal is the server's own: only Bob has the choice.
		const shells = await screen.findAllByLabelText('Shell');
		expect(shells).toHaveLength(1);
		const shell = shells[0] as HTMLSelectElement;
		await waitFor(() =>
			expect(
				(shell.querySelector('option[value="host_account"]') as HTMLOptionElement).disabled
			).toBe(true)
		);

		await fireEvent.change(shell, { target: { value: 'sandboxed' } });
		await waitFor(() =>
			expect(backend.calls.find((c) => c.cmd === 'user_set_shell')?.args).toEqual({
				id: 'u2',
				shell: 'sandboxed'
			})
		);

		await fireEvent.change(shell, { target: { value: 'host_account' } });
		const login = screen.getByLabelText('Login on the server for Bob') as HTMLInputElement;
		expect(login.value).toBe('bob');
		await fireEvent.input(login, { target: { value: 'robert' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Save' }));
		await screen.findByText("Bob's terminal signs in to robert on the server.");
		expect(backend.calls.filter((c) => c.cmd === 'user_set_shell').at(-1)?.args).toEqual({
			id: 'u2',
			shell: 'host_account',
			hostLogin: 'robert'
		});
	});
});
