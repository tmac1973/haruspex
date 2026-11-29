import { invoke } from '@tauri-apps/api/core';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen } from '@testing-library/svelte';
import { tick } from 'svelte';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import type { CatalogEntry } from '#lib/ipc/gen/CatalogEntry.ts';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);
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
});
