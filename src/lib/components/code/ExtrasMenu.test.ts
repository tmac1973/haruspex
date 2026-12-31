import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';

import { imageModelsFor } from '#lib/testing/imageModels.ts';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';

const settings = vi.hoisted(() => ({
	codeHelpers: {} as Record<string, boolean>,
	codeHelperConfig: {} as Record<string, unknown>,
	mcpServers: [] as McpServerConfig[],
	imageModels: [] as ReturnType<typeof imageModelsFor>
}));
const mcpStatuses = vi.hoisted(() => ({
	byId: {} as Record<string, { type: 'Stopped' | 'Starting' | 'Ready' | 'Error' }>
}));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, (real) => ({
		overDefaults: true,
		settings: () => ({
			codeHelpers: settings.codeHelpers,
			codeHelperConfig: settings.codeHelperConfig,
			imageModels: settings.imageModels
		}),
		getLiveSettings: () => ({
			...real.getSettings(),
			codeHelpers: settings.codeHelpers,
			codeHelperConfig: settings.codeHelperConfig,
			imageModels: settings.imageModels
		}),
		startableMcpServers: () => settings.mcpServers.filter((s) => s.enabled && s.setupComplete)
	}))
);
vi.mock('#lib/stores/mcpServers.svelte.ts', () => ({
	mcpState: (id: string) => ({
		status: mcpStatuses.byId[id] ?? { type: 'Ready' },
		tools: [],
		busy: false,
		error: null,
		signInNeeded: null,
		connection: null,
		companion: null
	})
}));
const toasts = vi.hoisted(() => ({ showToast: vi.fn() }));
vi.mock('#lib/stores/toasts.svelte.ts', () => toasts);

import { helpers } from '#lib/helpers/registry.ts';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import ExtrasMenu from './ExtrasMenu.svelte';

function mcpServer(
	id: string,
	label: string,
	over: Partial<McpServerConfig> = {}
): McpServerConfig {
	return {
		id,
		label,
		enabled: true,
		source: { kind: 'catalog', entryId: id },
		secrets: {},
		toolEnabled: {},
		proxyUse: 'auto',
		setupComplete: true,
		addonProjects: [],
		access: { chat: true, code: true, shell: false },
		...over
	};
}

function session<T extends Record<string, unknown>>(over: T = {} as T) {
	return {
		helpers: null as string[] | null,
		mcpServers: null as string[] | null,
		readOnly: false,
		busy: false,
		setSessionHelpers: vi.fn(async () => {}),
		setSessionMcpServers: vi.fn(async () => {}),
		...over
	};
}

function open(s: ReturnType<typeof session>) {
	render(ExtrasMenu, { props: { session: s as never } });
	return fireEvent.click(screen.getByRole('button', { name: /Extras/ }));
}

const box = (name: string | RegExp) => screen.getByLabelText(name) as HTMLInputElement;

beforeEach(() => {
	settings.codeHelpers = {};
	settings.codeHelperConfig = {};
	settings.mcpServers = [];
	settings.imageModels = [];
	mcpStatuses.byId = {};
	toasts.showToast.mockReset();
	__setTransportRuntimeForTest(null);
});

describe('the Extras menu', () => {
	it('lists the helpers only, and counts the ones on', async () => {
		await open(session());
		// Web preview, Textures and To-do list are on by default; 3D is not, and
		// Sprites and icons needs an image model.
		screen.getByRole('button', { name: /Extras: 3/ });
		screen.getByText('Helpers');
		// One heading, and a box for each helper and nothing else.
		expect(document.querySelectorAll('.heading')).toHaveLength(1);
		expect(screen.getAllByRole('checkbox')).toHaveLength(helpers().length);
		expect(box('Web preview').checked).toBe(true);
		expect(box('3D').checked).toBe(false);
		expect((screen.getByText('Use defaults') as HTMLButtonElement).disabled).toBe(true);
	});

	it('shows helpers on as Settings has them until the session chooses', async () => {
		settings.codeHelpers = { '3d': true };
		const s = session();
		await open(s);
		screen.getByRole('button', { name: /Extras: 4/ });
		expect(box('3D').checked).toBe(true);
		await fireEvent.click(box('3D'));
		expect(s.setSessionHelpers).toHaveBeenCalledWith(['preview', 'textures', 'assets', 'todos']);
	});

	it('switches textures off for this session', async () => {
		const s = session();
		await open(s);
		expect(box('Textures').checked).toBe(true);
		await fireEvent.click(box('Textures'));
		expect(s.setSessionHelpers).toHaveBeenCalledWith(['preview', '-textures', 'assets', 'todos']);
	});

	it('switches the to-do list off for this session, a read-only one too', async () => {
		const s = session({ readOnly: true });
		await open(s);
		expect(box('To-do list').checked).toBe(true);
		await fireEvent.click(box('To-do list'));
		expect(s.setSessionHelpers).toHaveBeenCalledWith(['preview', 'textures', 'assets', '-todos']);
	});

	it('shows textures off once the session stored it', async () => {
		await open(session({ helpers: ['preview', '-textures'] }));
		expect(box('Textures').checked).toBe(false);
	});

	it('disables sprites without an image model, keeping the choice', async () => {
		await open(session({ helpers: ['assets', '-textures', '-todos'] }));
		screen.getByRole('button', { name: /Extras: 0/ });
		expect(box('Sprites and icons').checked).toBe(false);
		expect(box('Sprites and icons').disabled).toBe(true);
		expect(box('Sprites and icons').closest('label')?.title).toBe(
			'Needs an image model (Settings → Image generation).'
		);
	});

	it('offers sprites with an image model', async () => {
		settings.imageModels = imageModelsFor('local');
		const s = session();
		await open(s);
		screen.getByRole('button', { name: /Extras: 4/ });
		await fireEvent.click(box('Sprites and icons'));
		expect(s.setSessionHelpers).toHaveBeenCalledWith(['preview', 'textures', '-assets', 'todos']);
	});

	it('offers sprites in a browser too', async () => {
		settings.imageModels = imageModelsFor('local');
		__setTransportRuntimeForTest('browser');
		await open(session());
		expect(box('Sprites and icons').checked).toBe(true);
		expect(box('Sprites and icons').disabled).toBe(false);
	});

	it('closes on Escape', async () => {
		await open(session());
		await fireEvent.keyDown(window, { key: 'Enter' });
		screen.getByRole('dialog', { name: 'Extras' });
		await fireEvent.keyDown(window, { key: 'Escape' });
		expect(screen.queryByRole('dialog', { name: 'Extras' })).toBeNull();
	});

	it("counts the session's own choice", async () => {
		await open(session({ helpers: ['3d', 'preview', '-textures', '-todos'] }));
		screen.getByRole('button', { name: /Extras: 2/ });
	});

	it('goes back to the defaults', async () => {
		const s = session({ helpers: ['3d'] });
		await open(s);
		expect(box('3D').checked).toBe(true);
		await fireEvent.click(screen.getByText('Use defaults'));
		await vi.waitFor(() => expect(s.setSessionHelpers).toHaveBeenCalledWith(null));
	});

	it("can't turn on a writing helper in a read-only session", async () => {
		await open(session({ readOnly: true }));
		expect(box('3D').disabled).toBe(true);
	});

	it('says so when the change could not be saved', async () => {
		const s = session({
			setSessionHelpers: vi.fn(async () => Promise.reject(new Error('db')))
		});
		await open(s);
		await fireEvent.click(box('3D'));
		await vi.waitFor(() => expect(toasts.showToast).toHaveBeenCalled());
		expect(toasts.showToast.mock.calls[0][0]).toMatch(/Couldn't change the helpers: db/);
	});
});

describe('the Extras menu’s 3D delegate', () => {
	const settingsModel = { baseUrl: 'https://openrouter.ai/api', modelId: 'vendor/big' };
	const own = { baseUrl: 'http://gpu-box:8080', modelId: 'qwen-big' };

	function delegateSession(over: Record<string, unknown> = {}) {
		return session({
			helpers: ['3d'],
			helperConfig: null,
			setSessionHelperConfig: vi.fn<(config: unknown) => Promise<void>>(async () => {}),
			...over
		});
	}

	it('is shown only while the session has the 3D helper on', async () => {
		await open(delegateSession({ helpers: ['preview'] }));
		expect(screen.queryByText('3D delegate')).toBeNull();
	});

	it('shows the Settings model, then the session’s own', async () => {
		settings.codeHelperConfig = { '3d': { backend: settingsModel } };
		await open(delegateSession());
		screen.getByText('3D delegate');
		screen.getByText('vendor/big · OpenRouter');
	});

	it('marks a model set for this session only', async () => {
		settings.codeHelperConfig = { '3d': { backend: settingsModel } };
		await open(delegateSession({ helperConfig: { '3d': { backend: own } } }));
		screen.getByText('qwen-big · gpu-box:8080 · this session');
	});

	it('sets none for this session, keeping the other helpers’ settings', async () => {
		settings.codeHelperConfig = { '3d': { backend: settingsModel } };
		const s = delegateSession({ helperConfig: { search: { a: 1 } } });
		await open(s);
		await fireEvent.click(screen.getByRole('button', { name: 'Change…' }));
		// It follows Settings, so the picker opens there.
		expect((screen.getByRole('radio', { name: 'Settings' }) as HTMLInputElement).checked).toBe(
			true
		);
		await fireEvent.click(screen.getByRole('radio', { name: 'None' }));
		expect(screen.queryByRole('button', { name: 'None' })).toBeNull();
		await fireEvent.click(screen.getByRole('button', { name: 'Save' }));
		await vi.waitFor(() =>
			expect(s.setSessionHelperConfig).toHaveBeenCalledWith({
				search: { a: 1 },
				'3d': { backend: null }
			})
		);
	});

	it('goes back to the Settings model', async () => {
		const s = delegateSession({ helperConfig: { '3d': { backend: own } } });
		await open(s);
		await fireEvent.click(screen.getByRole('button', { name: 'Change…' }));
		await fireEvent.click(screen.getByRole('radio', { name: 'Settings' }));
		await fireEvent.click(screen.getByRole('button', { name: 'Save' }));
		await vi.waitFor(() => expect(s.setSessionHelperConfig).toHaveBeenCalledWith(null));
	});

	it('opens on None when the session has none', async () => {
		const s = delegateSession({ helperConfig: { '3d': { backend: null } } });
		await open(s);
		await fireEvent.click(screen.getByRole('button', { name: 'Change…' }));
		expect((screen.getByRole('radio', { name: 'None' }) as HTMLInputElement).checked).toBe(true);
		await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
		expect(s.setSessionHelperConfig).not.toHaveBeenCalled();
	});

	it('saves the picked model for this session', async () => {
		const s = delegateSession({ helperConfig: { '3d': { backend: own } } });
		await open(s);
		await fireEvent.click(screen.getByRole('button', { name: 'Change…' }));
		// The picker opens on the session's own model.
		await fireEvent.click(screen.getByRole('button', { name: 'Save' }));
		await vi.waitFor(() =>
			expect(s.setSessionHelperConfig).toHaveBeenCalledWith({
				'3d': { backend: expect.objectContaining(own) }
			})
		);
		// Plain data, not a $state proxy, so it can be cloned into the settings.
		const saved = s.setSessionHelperConfig.mock.calls[0][0];
		expect(structuredClone(saved)).toEqual({ '3d': { backend: own } });
	});
});

describe('the Extras menu’s MCP servers', () => {
	it('lists master-enabled servers sorted by label, follows Code defaults, and counts combined extras', async () => {
		settings.mcpServers = [
			mcpServer('srv-gh', 'GitHub', { access: { chat: true, code: true, shell: false } }),
			mcpServer('srv-bl', 'Blender', { access: { chat: false, code: false, shell: false } }),
			mcpServer('srv-off', 'Disabled', { enabled: false }),
			mcpServer('srv-inc', 'Incomplete', { setupComplete: false })
		];
		const s = session();
		await open(s);

		// 3 default helpers (Web preview, Textures, To-do list) + 1 default-on MCP server (GitHub) = 4
		screen.getByRole('button', { name: /Extras: 4/ });
		screen.getByText('MCP servers');
		expect(box(/^Blender/).checked).toBe(false);
		expect(box(/^GitHub/).checked).toBe(true);
		expect(screen.queryByText('Disabled')).toBeNull();
		expect(screen.queryByText('Incomplete')).toBeNull();
		expect((screen.getByText('Use defaults') as HTMLButtonElement).disabled).toBe(true);

		// Opting in an off-by-default server persists the full explicit list.
		await fireEvent.click(box(/^Blender/));
		expect(s.setSessionMcpServers).toHaveBeenCalledWith(['srv-bl', 'srv-gh']);
	});

	it('allows unchecking the last MCP server to an empty allowlist and resets both via Use defaults', async () => {
		settings.mcpServers = [mcpServer('srv-gh', 'GitHub')];
		const s = session({ helpers: ['3d', '-textures', '-todos'], mcpServers: ['srv-gh'] });
		await open(s);
		screen.getByRole('button', { name: /Extras: 2/ });

		await fireEvent.click(box(/^GitHub/));
		expect(s.setSessionMcpServers).toHaveBeenCalledWith([]);

		await fireEvent.click(screen.getByText('Use defaults'));
		await vi.waitFor(() => {
			expect(s.setSessionHelpers).toHaveBeenCalledWith(null);
			expect(s.setSessionMcpServers).toHaveBeenCalledWith(null);
		});
	});

	it('shows subtle status and read-only hints without disabling toggles, and disables while busy', async () => {
		settings.mcpServers = [
			mcpServer('srv-stop', 'Blender'),
			mcpServer('srv-start', 'Godot'),
			mcpServer('srv-err', 'Sentry')
		];
		mcpStatuses.byId = {
			'srv-stop': { type: 'Stopped' },
			'srv-start': { type: 'Starting' },
			'srv-err': { type: 'Error' }
		};
		const { unmount } = render(ExtrasMenu, {
			props: { session: session({ readOnly: true }) as never }
		});
		await fireEvent.click(screen.getByRole('button', { name: /Extras/ }));

		expect(box(/^Blender/).disabled).toBe(false);
		screen.getByText('stopped · read-only only');
		screen.getByText('starting… · read-only only');
		screen.getByText('failed · read-only only');
		unmount();

		await open(session({ busy: true, mcpServers: ['srv-stop'] }));
		expect(box(/^Blender/).disabled).toBe(true);
		expect((screen.getByText('Use defaults') as HTMLButtonElement).disabled).toBe(true);
	});

	it('toasts when saving MCP servers fails', async () => {
		settings.mcpServers = [mcpServer('srv-gh', 'GitHub')];
		const s = session({
			setSessionMcpServers: vi.fn(async () => Promise.reject(new Error('disk full')))
		});
		await open(s);
		await fireEvent.click(box(/^GitHub/));
		await vi.waitFor(() => expect(toasts.showToast).toHaveBeenCalled());
		expect(toasts.showToast.mock.calls[0][0]).toMatch(/Couldn't change MCP servers: disk full/);
	});
});
