import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen } from '@testing-library/svelte';

const state = vi.hoisted(() => ({
	settings: {} as Record<string, unknown>,
	mcp: [] as { id: string; label: string }[]
}));

vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		overDefaults: true,
		settings: () => state.settings,
		getLiveSettings: () => state.settings as never,
		startableMcpServers: () => state.mcp
	})
);

import LeanModeSetting from './LeanModeSetting.svelte';

const paused = () => screen.getAllByRole('listitem').map((li) => li.textContent?.trim());

beforeEach(() => {
	state.settings = { leanMode: true, leanFileWrites: false, sandboxEnabled: false };
	state.mcp = [];
});

describe('LeanModeSetting', () => {
	it('lists what lean mode turns off', () => {
		state.mcp = [{ id: 'a', label: 'Blender' }];
		render(LeanModeSetting);
		expect(paused()).toContain('The Code and Shell tabs');
		expect(paused()).toContain('MCP: Blender');
	});

	it('lists two MCP servers of the same name (#2125)', () => {
		state.mcp = [
			{ id: 'a', label: 'GitHub' },
			{ id: 'b', label: 'GitHub' }
		];
		render(LeanModeSetting);
		expect(paused().filter((t) => t === 'MCP: GitHub')).toHaveLength(2);
	});

	it('lists nothing while lean mode is off', () => {
		state.settings = { ...state.settings, leanMode: false };
		render(LeanModeSetting);
		expect(screen.queryByRole('list')).toBeNull();
	});
});
