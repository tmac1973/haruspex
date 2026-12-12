import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';

const m = vi.hoisted(() => ({
	notice: null as string | null,
	found: '/home/me/r' as string | null,
	origin: true,
	probe: { available: true, reason: null, blocked: [] } as {
		available: boolean;
		reason: string | null;
		blocked: string[];
	},
	grant: vi.fn()
}));

vi.mock('@tauri-apps/api/core', () => ({
	invoke: vi.fn(async (cmd: string, a: { roots: string[] }) => {
		if (cmd === 'command_sandbox_probe') return m.probe;
		return cmd === 'code_checkout_find' && m.origin ? a.roots[0] : null;
	})
}));
vi.mock('#lib/home/github.ts', async (orig) => ({
	...(await orig<object>()),
	serverNotice: () => m.notice
}));
vi.mock('#lib/ipc/rpc.ts', () => ({
	rpc: { command_sandbox_grant_toolchains: m.grant }
}));
vi.mock('#lib/code/checkoutOf.ts', () => ({ checkoutOf: async () => m.found }));

import Editor from './Editor.svelte';
import { gitHubRequestsDefaults, type GitHubRequestsConfig } from './config';

beforeEach(() => {
	m.notice = null;
	m.found = '/home/me/r';
	m.origin = true;
	m.probe = { available: true, reason: null, blocked: [] };
	m.grant.mockReset();
});

function setup(config: GitHubRequestsConfig = gitHubRequestsDefaults()) {
	const c = config as unknown as Record<string, unknown>;
	render(Editor, { config: c });
	return config;
}

describe('GitHub requests editor', () => {
	it('says how to start a request', () => {
		setup();
		expect(screen.getByText('/haruspex investigate or /haruspex fix')).toBeTruthy();
	});

	it("says when fix can't run on this computer, and why", async () => {
		m.probe = { available: false, reason: 'user namespaces are blocked', blocked: [] };
		setup();
		const line = await screen.findByText(/Fix needs a network sandbox/);
		expect(line.getAttribute('title')).toBe('user namespaces are blocked');
	});

	it('says nothing about fix where the sandbox works', async () => {
		setup();
		await Promise.resolve();
		expect(screen.queryByText(/Fix needs a network sandbox/)).toBeNull();
	});

	it("says what to do while GitHub isn't running", () => {
		m.notice = 'Start GitHub in Settings → MCP servers.';
		setup();
		expect(screen.getByText('Start GitHub in Settings → MCP servers.')).toBeTruthy();
	});

	it('fills the checkout from a Code session in a clone of the repo', async () => {
		const cfg = setup();
		const input = screen.getByLabelText('Repository');
		await fireEvent.input(input, { target: { value: 'o/r' } });
		await fireEvent.blur(input);
		await waitFor(() => expect(cfg.repos[0].checkout).toBe('/home/me/r'));
	});

	it('warns when a checkout is a clone of another repo', async () => {
		m.origin = false;
		setup({ repos: [{ repo: 'o/r', checkout: '/home/me/other' }], dailyLimit: 5 });
		expect(await screen.findByText(/Not a checkout of o\/r/)).toBeTruthy();
	});

	it('turns the daily limit off with No limit', async () => {
		const cfg = setup();
		await fireEvent.click(screen.getByLabelText('No limit'));
		expect(cfg.dailyLimit).toBeNull();
	});
});

describe("toolchains fix's sandbox can't read", () => {
	const nodejs = 'C:\\Program Files\\nodejs';

	it('names them in the tooltip and offers to let it read them', async () => {
		m.probe = { available: true, reason: null, blocked: [nodejs] };
		setup();
		const line = await screen.findByText(/can't read one of your toolchains/);
		expect(line.getAttribute('title')).toBe(nodejs);
		expect(screen.getByRole('button', { name: 'Let it read them' })).toBeTruthy();
	});

	it('says nothing when the sandbox reads them all', async () => {
		setup();
		await waitFor(() => expect(screen.queryByText(/can't read/)).toBeNull());
	});

	it('drops the notice once Windows has granted them', async () => {
		m.probe = { available: true, reason: null, blocked: [nodejs] };
		m.grant.mockResolvedValue({ available: true, reason: null, blocked: [] });
		setup();
		await fireEvent.click(await screen.findByRole('button', { name: 'Let it read them' }));
		expect(m.grant).toHaveBeenCalledOnce();
		await waitFor(() => expect(screen.queryByText(/can't read/)).toBeNull());
	});

	it('says why nothing changed', async () => {
		m.probe = { available: true, reason: null, blocked: [nodejs] };
		m.grant.mockRejectedValue('Nothing changed: the administrator prompt was declined.');
		setup();
		await fireEvent.click(await screen.findByRole('button', { name: 'Let it read them' }));
		expect(await screen.findByText(/administrator prompt was declined/)).toBeTruthy();
		expect(screen.getByText(/can't read one of your toolchains/)).toBeTruthy();
	});
});
