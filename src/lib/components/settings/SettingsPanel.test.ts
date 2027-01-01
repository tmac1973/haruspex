import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen } from '@testing-library/svelte';
import { tick } from 'svelte';

const presets = [
	{
		id: 'gmail',
		label: 'Gmail',
		imap_host: 'imap.gmail.com',
		imap_port: 993,
		imap_tls: 'implicit',
		smtp_host: 'smtp.gmail.com',
		smtp_port: 465,
		smtp_tls: 'implicit',
		requires_2fa: true,
		app_password_url: 'https://example.com/app-passwords'
	}
];

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore(
		{
			email_list_providers: () => presets,
			mcp_runtimes_available: { node: false, uv: false },
			get_active_model_path: null,
			get_models_dir: null
		},
		// The sections load lists on mount; an array is the shape that keeps
		// their `$derived` chains valid without mocking each one by name.
		() => []
	)
);
vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);

import SettingsPanel from '#lib/components/settings/SettingsPanel.svelte';

/** Click a settings rail item by its visible label. */
function rail(label: string): HTMLElement {
	const found = screen.getAllByRole('button').find((b) => b.textContent?.trim() === label);
	if (!found) throw new Error(`no rail item called ${label}`);
	return found;
}

/** Wait for the page to show `text`, or to stop showing it. */
const shows = (text: string) => vi.waitFor(() => expect(document.body.textContent).toContain(text));
const hides = (text: string) =>
	vi.waitFor(() => expect(document.body.textContent).not.toContain(text));

beforeEach(() => {
	localStorage.clear();
});

describe('settings navigation', () => {
	/**
	 * The bug this exists for: the sections edit a working copy held in
	 * `$state`, and handing that back to the store put a Svelte proxy inside
	 * the settings object. `structuredClone` throws `DataCloneError` on a
	 * proxy, so the next time the section mounted its own initialiser threw —
	 * which in a Svelte template aborts the render and leaves the panel stuck
	 * on whichever page it was already showing. Nothing appeared to happen
	 * when you clicked.
	 */
	it('returns to Integrations after an account was added and left unsaved', async () => {
		render(SettingsPanel, { props: { onclose: () => {} } });

		rail('Integrations').click();
		await shows('with Allow sending drafts messages');

		(await screen.findByText('Add email account')).click();
		await tick();

		rail('General').click();
		await hides('with Allow sending drafts messages');

		rail('Integrations').click();
		await shows('with Allow sending drafts messages');
	});

	it('returns to Integrations after a calendar account was added', async () => {
		// Same trap, same shape, different section — CalendarSection holds its
		// accounts in `$state` and persists them the same way.
		render(SettingsPanel, { props: { onclose: () => {} } });

		rail('Integrations').click();
		(await screen.findByText('Add a calendar link')).click();
		await tick();

		rail('General').click();
		await hides('Calendar & Contacts');
		rail('Integrations').click();
		await shows('Calendar & Contacts');
	});

	it('moves between every section without getting stuck', async () => {
		render(SettingsPanel, { props: { onclose: () => {} } });

		for (const [label, marker] of [
			['Inference', 'Inference'],
			['Memory', 'Memory'],
			['Network', 'Network'],
			['Screen', 'Screen capture'],
			['Integrations', 'with Allow sending drafts messages'],
			['MCP servers', 'MCP integrations'],
			['General', 'General']
		] as const) {
			rail(label).click();
			await vi.waitFor(() =>
				expect(document.body.textContent, `after clicking ${label}`).toContain(marker)
			);
		}
	});

	it('lists API keys right after Inference, and keeps the key list out of Inference', async () => {
		render(SettingsPanel, { props: { onclose: () => {} } });

		const labels = screen.getAllByRole('button').map((b) => b.textContent?.trim());
		expect(labels[labels.indexOf('Inference') + 1]).toBe('API keys');

		rail('Inference').click();
		await shows('Inference backend');
		expect(document.body.textContent).not.toContain('Saved keys');

		rail('API keys').click();
		await shows('Saved keys');
		screen.getByRole('button', { name: 'Add key' });
		screen.getByPlaceholderText('Name (e.g. OpenRouter)');
	});

	it('keeps MCP servers out of Integrations', async () => {
		render(SettingsPanel, { props: { onclose: () => {} } });

		rail('Integrations').click();
		await shows('Calendar & Contacts');
		expect(document.body.textContent).not.toContain('MCP integrations');

		rail('MCP servers').click();
		await shows('MCP integrations');
		expect(document.body.textContent).not.toContain('Calendar & Contacts');
	});

	it('counts MCP servers that need the user on the rail', async () => {
		const { invoke } = await import('@tauri-apps/api/core');
		const { refreshUpdateStatuses } = await import('#lib/stores/mcpUpdate.svelte.ts');
		vi.mocked(invoke).mockImplementationOnce(async () => [
			{
				serverId: 's',
				installedVersion: '1',
				pinnedVersion: '2',
				updateAvailable: true,
				blockedReason: null
			}
		]);
		await refreshUpdateStatuses([
			{
				id: 's',
				label: 'S',
				enabled: true,
				source: { kind: 'catalog', entryId: 'e' },
				secrets: {},
				toolEnabled: {},
				proxyUse: 'auto',
				setupComplete: true,
				addonProjects: [],
				access: { chat: true, code: true, shell: false }
			}
		]);
		render(SettingsPanel, { props: { onclose: () => {} } });

		// The count sits beside the label without changing the button's name.
		const mcp = screen.getByRole('button', { name: 'MCP servers' });
		expect(mcp.title).toBe('1 need attention');
		expect(mcp.textContent).toContain('1');

		await refreshUpdateStatuses([]);
		await vi.waitFor(() => expect(rail('MCP servers').title).toBe(''));
	});
});

describe('settings in a browser', () => {
	it('sends the sections core refuses to this computer, and keeps the rest', async () => {
		const { __setTransportRuntimeForTest } = await import('#lib/ipc/transport.ts');
		__setTransportRuntimeForTest('browser');
		try {
			render(SettingsPanel);
			rail('MCP servers').click();
			await shows('Change these on the computer Haruspex runs on.');
			expect(document.body.textContent).not.toContain('MCP integrations');
			for (const name of [
				'Skills',
				'API keys',
				'Network',
				'Integrations',
				'Cameras',
				'Guest chat'
			]) {
				rail('Chat').click();
				await hides('Change these on the computer Haruspex runs on.');
				rail(name).click();
				await shows('Change these on the computer Haruspex runs on.');
			}
			rail('Chat').click();
			await hides('Change these on the computer Haruspex runs on.');
		} finally {
			__setTransportRuntimeForTest(null);
		}
	});

	it("opens a server user's own accounts, MCP servers and skills, and keeps the server's shut", async () => {
		const { __setTransportRuntimeForTest } = await import('#lib/ipc/transport.ts');
		const { resolveSessionRole, __resetSessionRoleForTest } =
			await import('#lib/stores/sessionRole.svelte.ts');
		const origFetch = globalThis.fetch;
		const json = (body: unknown) =>
			new Response(JSON.stringify(body), {
				status: 200,
				headers: { 'Content-Type': 'application/json' }
			});
		// A user who isn't an admin and has no Settings scope; every section's
		// own call gets the empty list the Tauri mock above gives.
		globalThis.fetch = vi.fn(async (url: RequestInfo | URL) =>
			String(url).endsWith('/api/v1/session')
				? json({
						role: 'owner',
						scopes: { read: true, drive: true, approve: true, settings: false, admin: false },
						user_id: 'bob-id',
						shell: 'off'
					})
				: json([])
		) as unknown as typeof fetch;
		__setTransportRuntimeForTest('browser');
		try {
			await resolveSessionRole();
			render(SettingsPanel);
			for (const name of ['Integrations', 'MCP servers', 'Skills']) {
				rail('Cameras').click();
				await shows('Change these on the computer Haruspex runs on.');
				rail(name).click();
				await hides('Change these on the computer Haruspex runs on.');
				expect(document.body.textContent).not.toContain('can look at settings but not change them');
			}
			// Their spoken language is their own; the speech model is the server's.
			rail('Audio').click();
			const off = (label: RegExp) => screen.getByLabelText(label).matches(':disabled');
			await vi.waitFor(() => expect(off(/Spoken language/)).toBe(false));
			expect(off(/^Speech model/)).toBe(true);
			expect(off(/Audio output/)).toBe(false);
			for (const name of ['API keys', 'Network', 'Guest chat']) {
				rail(name).click();
				await shows('Change these on the computer Haruspex runs on.');
			}
		} finally {
			globalThis.fetch = origFetch;
			__setTransportRuntimeForTest(null);
			__resetSessionRoleForTest();
		}
	});
});
