import { invoke } from '@tauri-apps/api/core';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import { invokeRouter } from '#lib/testing/invoke.ts';

import McpOwnAppForm from '#lib/components/settings/McpOwnAppForm.svelte';

function remote(over: Partial<McpServerConfig> = {}): McpServerConfig {
	return {
		id: 'srv-form',
		label: 'Asana',
		enabled: true,
		source: { kind: 'remote', url: 'https://mcp.asana.com/v2/mcp' },
		secrets: {},
		toolEnabled: {},
		proxyUse: 'auto',
		setupComplete: true,
		addonProjects: [],
		access: { chat: true, code: true, shell: false },
		...over
	};
}

beforeEach(() => {
	vi.mocked(invoke).mockReset();
	vi.mocked(invoke).mockResolvedValue(null);
});

describe('the own-app form', () => {
	it('shows the redirect URL for the port typed, and saves', async () => {
		const onchange = vi.fn();
		const ondone = vi.fn();
		render(McpOwnAppForm, { props: { config: remote(), onchange, ondone } });
		screen.getByText('http://127.0.0.1:53682/callback');

		await fireEvent.input(screen.getByLabelText('Client ID'), { target: { value: 'cid' } });
		await fireEvent.input(screen.getByLabelText('Callback port'), { target: { value: '9000' } });
		screen.getByText('http://127.0.0.1:9000/callback');
		await fireEvent.click(screen.getByRole('button', { name: 'Save' }));

		await vi.waitFor(() => expect(ondone).toHaveBeenCalled());
		expect(invoke).toHaveBeenCalledWith('mcp_remote_set_own_app', {
			id: 'srv-form',
			clientId: 'cid',
			clientSecret: null,
			port: 9000
		});
		expect(onchange.mock.calls[0][0].storedSecrets).toEqual(['oauthClient']);
	});

	it('fills in a saved app, never its secret, and can stop using it', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({ mcp_remote_own_app: { clientId: 'saved-id', hasSecret: true, port: 9100 } })
		);
		const onchange = vi.fn();
		render(McpOwnAppForm, {
			props: { config: remote({ storedSecrets: ['oauthClient'] }), onchange, ondone: () => {} }
		});
		await vi.waitFor(() =>
			expect((screen.getByLabelText('Client ID') as HTMLInputElement).value).toBe('saved-id')
		);
		const secret = screen.getByLabelText('Client secret') as HTMLInputElement;
		expect(secret.value).toBe('');
		expect(secret.placeholder).toContain('leave blank to keep it');

		await fireEvent.click(screen.getByRole('button', { name: 'Stop using it' }));
		await vi.waitFor(() => expect(onchange).toHaveBeenCalled());
		expect(onchange.mock.calls[0][0].storedSecrets).toEqual([]);
	});

	it('says why Rust refused it', async () => {
		vi.mocked(invoke).mockRejectedValue('Use a port from 1024 to 65535.');
		render(McpOwnAppForm, { props: { config: remote(), onchange: () => {}, ondone: () => {} } });
		await fireEvent.input(screen.getByLabelText('Client ID'), { target: { value: 'cid' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Save' }));
		await screen.findByText('Use a port from 1024 to 65535.');
	});

	it("reads a Google desktop client's file, with no redirect or port to set", async () => {
		const onchange = vi.fn();
		const config = remote({
			label: 'Google Drive',
			source: { kind: 'remote', url: 'https://drivemcp.googleapis.com/mcp/v1' },
			signInGroup: 'g1'
		});
		render(McpOwnAppForm, { props: { config, onchange, ondone: () => {} } });
		expect(screen.queryByText(/127\.0\.0\.1/)).toBeNull();
		expect(screen.queryByLabelText('Callback port')).toBeNull();

		const file = new File(
			[
				JSON.stringify({
					installed: { client_id: 'c.apps.googleusercontent.com', client_secret: 's' }
				})
			],
			'client.json',
			{ type: 'application/json' }
		);
		await fireEvent.change(screen.getByLabelText('Client JSON file'), {
			target: { files: [file] }
		});
		await vi.waitFor(() =>
			expect((screen.getByLabelText('Client ID') as HTMLInputElement).value).toBe(
				'c.apps.googleusercontent.com'
			)
		);
		await fireEvent.click(screen.getByRole('button', { name: 'Save' }));
		await vi.waitFor(() =>
			expect(invoke).toHaveBeenCalledWith('mcp_remote_set_own_app', {
				id: 'g1',
				clientId: 'c.apps.googleusercontent.com',
				clientSecret: 's',
				port: 53682
			})
		);
	});

	it("refuses a Google web client's file", async () => {
		const config = remote({
			source: { kind: 'remote', url: 'https://drivemcp.googleapis.com/mcp/v1' }
		});
		render(McpOwnAppForm, { props: { config, onchange: () => {}, ondone: () => {} } });
		const file = new File(
			[JSON.stringify({ web: { client_id: 'c', client_secret: 's' } })],
			'w.json'
		);
		await fireEvent.change(screen.getByLabelText('Client JSON file'), {
			target: { files: [file] }
		});
		await screen.findByText('That is a web client. Make a Desktop app client and choose its file.');
	});
});
