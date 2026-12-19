import { invoke } from '@tauri-apps/api/core';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen } from '@testing-library/svelte';
import { tick } from 'svelte';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import type { CatalogEntry } from '#lib/ipc/gen/CatalogEntry.ts';

vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);

import McpServerRow from '#lib/components/settings/McpServerRow.svelte';
import { refreshUpdateStatuses } from '#lib/stores/mcpUpdate.svelte.ts';
import { invokeRouter } from '#lib/testing/invoke.ts';

const ID = 'row-1';

function config(over: Partial<McpServerConfig> = {}): McpServerConfig {
	return {
		id: ID,
		label: 'Godot',
		enabled: true,
		source: { kind: 'catalog', entryId: 'godot' },
		secrets: {},
		toolEnabled: {},
		proxyUse: 'auto',
		setupComplete: true,
		addonProjects: [],
		access: { chat: true, code: true, shell: false },
		...over
	};
}

const ENTRY: CatalogEntry = {
	id: 'godot',
	name: 'Godot',
	description: 'd',
	homepage: 'h',
	acquisition: { kind: 'pypi', package: 'godot-editor-mcp', version: '2026.10.1', entrypoint: 'g' },
	command: { args: [], env: {}, files: {}, passDisplay: false },
	defaultTools: [],
	setup: [
		{
			kind: 'addon',
			label: 'Add the plugin',
			url: 'https://e.test/a.zip',
			sha256: 'x',
			marker: 'project.godot',
			installPath: 'addons/x',
			help: null,
			optional: false
		}
	],
	companion: null,
	provenance: null,
	blockedVersions: []
};

async function withStatus(
	updateAvailable: boolean,
	blockedReason: string | null = null
): Promise<void> {
	vi.mocked(invoke).mockImplementation(
		invokeRouter({
			mcp_update_status: [
				{
					serverId: ID,
					installedVersion: '2026.9.2',
					pinnedVersion: '2026.10.1',
					updateAvailable,
					blockedReason
				}
			],
			mcp_existing_dirs: ['/games/one']
		})
	);
	await refreshUpdateStatuses([config()]);
}

beforeEach(() => {
	vi.mocked(invoke).mockReset();
	vi.mocked(invoke).mockResolvedValue(null);
});

describe('signing in', () => {
	const remote = (over: Partial<McpServerConfig> = {}): McpServerConfig =>
		config({
			id: 'row-remote',
			label: 'Linear',
			source: { kind: 'remote', url: 'https://mcp.linear.app/mcp' },
			...over
		});

	it('offers Sign in when the server asks for it, and connects after', async () => {
		vi.mocked(invoke).mockRejectedValue('SIGN_IN_REQUIRED:Linear needs you to sign in.');
		const onchange = vi.fn();
		render(McpServerRow, {
			props: { config: remote(), entry: null, onchange, onremove: () => {} }
		});
		screen.getByRole('button', { name: 'Start' }).click();
		const signIn = await screen.findByRole('button', { name: 'Sign in' });
		screen.getByText('Linear needs you to sign in.');
		expect(screen.queryByRole('button', { name: 'Sign out' })).toBeNull();

		vi.mocked(invoke).mockImplementation(
			invokeRouter({ mcp_list_tools: [], mcp_probe_companion: { kind: 'unknown' } })
		);
		signIn.click();
		await vi.waitFor(() => expect(onchange).toHaveBeenCalled());
		expect(onchange.mock.calls[0][0].storedSecrets).toEqual(['oauth']);
		const called = vi.mocked(invoke).mock.calls.map((c) => c[0]);
		expect(called).toContain('mcp_remote_sign_in');
		await vi.waitFor(() => expect(screen.queryByRole('button', { name: 'Sign in' })).toBeNull());
	});

	it('offers Sign out once signed in', async () => {
		render(McpServerRow, {
			props: {
				config: remote({ id: 'row-remote-2', storedSecrets: ['oauth'] }),
				entry: null,
				onchange: () => {},
				onremove: () => {}
			}
		});
		await tick();
		screen.getByRole('button', { name: 'Sign out' });
	});

	it('opens Your own app when the service lets no app register itself', async () => {
		vi.mocked(invoke).mockRejectedValue('SIGN_IN_REQUIRED:Asana needs you to sign in.');
		render(McpServerRow, {
			props: {
				config: remote({ id: 'row-remote-own', label: 'Asana' }),
				entry: null,
				onchange: () => {},
				onremove: () => {}
			}
		});
		screen.getByRole('button', { name: 'Start' }).click();
		const signIn = await screen.findByRole('button', { name: 'Sign in' });
		expect(screen.queryByLabelText('Client ID')).toBeNull();

		vi.mocked(invoke).mockRejectedValue(
			"Asana doesn't let apps register themselves. Register Haruspex with it, then enter the app's details under Your own app."
		);
		signIn.click();
		await screen.findByLabelText('Client ID');
		screen.getByText('http://127.0.0.1:53682/callback');
	});

	it("opens Google's form without repeating what it says", async () => {
		vi.mocked(invoke).mockRejectedValue('SIGN_IN_REQUIRED:Google Drive needs you to sign in.');
		render(McpServerRow, {
			props: {
				config: remote({
					id: 'row-remote-google',
					label: 'Google Drive',
					source: { kind: 'remote', url: 'https://drivemcp.googleapis.com/mcp/v1' }
				}),
				entry: null,
				onchange: () => {},
				onremove: () => {}
			}
		});
		screen.getByRole('button', { name: 'Start' }).click();
		const signIn = await screen.findByRole('button', { name: 'Sign in' });
		vi.mocked(invoke).mockRejectedValue(
			"Google Drive doesn't let apps register themselves. Register Haruspex with it, then enter the app's details under Your own app."
		);
		signIn.click();
		await screen.findByLabelText('Client JSON file');
		expect(screen.queryByText(/doesn't let apps register themselves/)).toBeNull();
	});

	it('says when it signs in as the user’s own app', async () => {
		render(McpServerRow, {
			props: {
				config: remote({ id: 'row-remote-own-2', storedSecrets: ['oauthClient'] }),
				entry: null,
				onchange: () => {},
				onremove: () => {}
			}
		});
		await tick();
		screen.getByText('Signs in as your own app.');
		screen.getByRole('button', { name: 'Your own app' });
	});

	it('says so when the service would not end its access', async () => {
		vi.mocked(invoke).mockImplementation(invokeRouter({ mcp_remote_sign_out: false }));
		render(McpServerRow, {
			props: {
				config: remote({ id: 'row-remote-3', storedSecrets: ['oauth'] }),
				entry: null,
				onchange: () => {},
				onremove: () => {}
			}
		});
		screen.getByRole('button', { name: 'Sign out' }).click();
		await screen.findByText(/remove it in the service's settings/);
	});
});

describe('stopping and the Enabled switch', () => {
	const running = () =>
		invokeRouter({
			mcp_list_tools: [],
			mcp_probe_companion: { kind: 'unknown' }
		});

	it('swaps Start for Stop while running, and Stop disconnects', async () => {
		vi.mocked(invoke).mockImplementation(running());
		render(McpServerRow, {
			props: {
				config: config({ id: 'row-stop' }),
				entry: ENTRY,
				onchange: () => {},
				onremove: () => {}
			}
		});
		screen.getByRole('button', { name: 'Start' }).click();
		const stop = await screen.findByRole('button', { name: 'Stop' });
		expect(screen.queryByRole('button', { name: 'Start' })).toBeNull();
		stop.click();
		await screen.findByRole('button', { name: 'Start' });
		expect(vi.mocked(invoke).mock.calls.map((c) => c[0])).toContain('mcp_stop_server');
	});

	it('turning Enabled off stops a running server, and on starts it again', async () => {
		vi.mocked(invoke).mockImplementation(running());
		const onchange = vi.fn();
		const { rerender } = render(McpServerRow, {
			props: { config: config({ id: 'row-toggle' }), entry: ENTRY, onchange, onremove: () => {} }
		});
		screen.getByRole('button', { name: 'Start' }).click();
		await screen.findByRole('button', { name: 'Stop' });

		screen.getByRole('checkbox', { name: 'Enabled' }).click();
		await screen.findByRole('button', { name: 'Start' });
		expect(onchange.mock.calls.at(-1)?.[0].enabled).toBe(false);

		await rerender({ config: config({ id: 'row-toggle', enabled: false }) });
		screen.getByRole('checkbox', { name: 'Enabled' }).click();
		await screen.findByRole('button', { name: 'Stop' });
		expect(onchange.mock.calls.at(-1)?.[0].enabled).toBe(true);
	});
});

describe('the Update button', () => {
	it('shows only when the catalog pins a newer version', async () => {
		await withStatus(false);
		const { unmount } = render(McpServerRow, {
			props: { config: config(), entry: ENTRY, onchange: () => {}, onremove: () => {} }
		});
		expect(screen.queryByRole('button', { name: 'Update' })).toBeNull();
		unmount();

		await withStatus(true);
		render(McpServerRow, {
			props: { config: config(), entry: ENTRY, onchange: () => {}, onremove: () => {} }
		});
		screen.getByText('Version 2026.10.1 is available.');
		screen.getByRole('button', { name: 'Update' });
	});

	it('drops projects that have gone, then lists the rest before overwriting them', async () => {
		await withStatus(true);
		const onchange = vi.fn();
		render(McpServerRow, {
			props: {
				config: config({ addonProjects: ['/games/one', '/games/gone'] }),
				entry: ENTRY,
				onchange,
				onremove: () => {}
			}
		});
		screen.getByRole('button', { name: 'Update' }).click();
		await vi.waitFor(() => screen.getByText('/games/one'));
		await tick();

		expect(screen.queryByText('/games/gone')).toBeNull();
		expect(onchange).toHaveBeenCalledWith(
			expect.objectContaining({ addonProjects: ['/games/one'] })
		);
		// Nothing is downloaded until the user says yes.
		expect(invoke).not.toHaveBeenCalledWith('mcp_update_stage', expect.anything());
	});
});

describe('what the card says', () => {
	const props = () => ({ config: config(), entry: ENTRY, onchange: () => {}, onremove: () => {} });

	it('marks a server with an update next to its name', async () => {
		await withStatus(true);
		render(McpServerRow, { props: props() });
		expect(screen.getByRole('heading', { name: /Godot/ }).textContent).toContain('Update');
	});

	it('shows a blocked version’s reason, offers Update, and will not start it', async () => {
		await withStatus(true, 'Leaks tokens.');
		render(McpServerRow, { props: props() });
		screen.getByText('Stopped for a security problem: Leaks tokens.');
		screen.getByRole('button', { name: 'Update' });
		const start = screen.getByRole('button', { name: 'Start' }) as HTMLButtonElement;
		expect(start.disabled).toBe(true);
		expect(start.title).toBe('Update to start it.');
	});

	it('renders Chat, Code and Shell (Full access) toggles and updates config.access', () => {
		const onchange = vi.fn();
		render(McpServerRow, {
			props: { config: config(), entry: ENTRY, onchange, onremove: () => {} }
		});
		const chat = screen.getByLabelText('Chat') as HTMLInputElement;
		const code = screen.getByLabelText('Code') as HTMLInputElement;
		const shell = screen.getByLabelText('Shell (Full access)') as HTMLInputElement;
		expect(chat.checked).toBe(true);
		expect(code.checked).toBe(true);
		expect(shell.checked).toBe(false);

		chat.click();
		expect(onchange).toHaveBeenLastCalledWith(
			expect.objectContaining({ access: { chat: false, code: true, shell: false } })
		);
		shell.click();
		expect(onchange).toHaveBeenLastCalledWith(
			expect.objectContaining({ access: { chat: true, code: true, shell: true } })
		);
	});

	it('shows the Extras menu hint on all cards and the GitHub Home/PR note for GitHub catalog entries only', () => {
		const { unmount } = render(McpServerRow, {
			props: { config: config(), entry: ENTRY, onchange: () => {}, onremove: () => {} }
		});
		screen.getByText('Code sessions can override this in their Extras menu.');
		expect(screen.queryByText(/Home cards and PR badges/)).toBeNull();
		unmount();

		render(McpServerRow, {
			props: {
				config: config({ label: 'GitHub', source: { kind: 'catalog', entryId: 'github' } }),
				entry: { ...ENTRY, id: 'github', name: 'GitHub' },
				onchange: () => {},
				onremove: () => {}
			}
		});
		screen.getByText(
			'Code sessions can override this in their Extras menu. Home cards and PR badges still use GitHub while this server is enabled.'
		);
	});

	it('opens Tools for a Code-only or all-off server without crashing budget evaluation', async () => {
		render(McpServerRow, {
			props: {
				config: config({ access: { chat: false, code: false, shell: false } }),
				entry: ENTRY,
				onchange: () => {},
				onremove: () => {}
			}
		});
		screen.getByRole('button', { name: 'Tools' }).click();
		await tick();
		screen.getByText(/No tools discovered yet/);
	});
});
