import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';

const store = vi.hoisted(() => ({
	allowed: true,
	state: 'not_configured',
	detail: null as string | null,
	address: null as string | null,
	byHand: null as { label: string } | null,
	checkAppToolchest: vi.fn(async () => {}),
	connectAppToolchest: vi.fn(async () => {}),
	adoptAppToolchest: vi.fn(async () => {}),
	disconnectAppToolchest: vi.fn(async () => {}),
	signInAppToolchest: vi.fn(async () => {}),
	trustNewCertificate: vi.fn(async () => {}),
	offered: null as unknown,
	findAppToolchest: vi.fn()
}));
vi.mock('#lib/stores/appToolchest.svelte.ts', () => ({
	...store,
	mayConnectAppToolchest: () => store.allowed,
	appToolchest: () => ({
		state: store.state,
		detail: store.detail,
		address: store.address,
		offered: store.offered,
		checking: false
	}),
	appToolchestServer: () => (store.address ? { id: 'mcp-1' } : null),
	defaultAppToolchestUrl: async () => 'http://localhost:8080',
	handAddedFor: () => store.byHand,
	isLoopback: (a: string) => a.includes('localhost'),
	isUnencrypted: (a: string) => a.includes('hub.lan')
}));
const openInBrowser = vi.hoisted(() => vi.fn(async () => {}));
vi.mock('#lib/utils/openInBrowser.ts', () => ({ openInBrowser }));

const who = vi.hoisted(() => ({ admin: false, id: null as string | null }));
vi.mock('#lib/stores/sessionRole.svelte.ts', () => ({
	isAdminSession: () => who.admin,
	sessionUserId: () => who.id
}));
vi.mock('./DeployedApps.svelte', async () => await import('./DeployedApps.fixture.svelte'));

import AppToolchestSection from './AppToolchestSection.svelte';

const found = {
	version: '0.1.0',
	mcpUrl: 'http://localhost:8080/mcp',
	otherAddress: null,
	toolchestId: 'srv-1',
	certificate: null
};
const own = {
	...found,
	mcpUrl: 'https://hub.lan:8443/mcp',
	certificate: { caPem: 'PEM', fingerprint: 'AB:CD', replaces: null as string | null }
};
const button = (name: string) => screen.findByRole('button', { name });

beforeEach(() => {
	vi.clearAllMocks();
	Object.assign(store, {
		allowed: true,
		state: 'not_configured',
		detail: null,
		address: null,
		byHand: null,
		offered: null
	});
	store.findAppToolchest.mockResolvedValue(found);
	Object.assign(who, { admin: false, id: null });
});

it("shows everyone's apps to the admins of a server with users only", () => {
	for (const [admin, id, shown] of [
		[true, 'u1', 1],
		[true, null, 0],
		[false, null, 0]
	] as const) {
		Object.assign(who, { admin, id });
		const { unmount } = showConnected('ready');
		expect(screen.queryAllByTestId('deployed-apps')).toHaveLength(shown);
		unmount();
	}
});

function showConnected(
	state: string,
	address = 'http://localhost:8080',
	detail: string | null = null
) {
	Object.assign(store, { state, address, detail });
	return render(AppToolchestSection);
}

describe('AppToolchestSection', () => {
	it('finds one on this computer when nothing is configured, and connects it', async () => {
		render(AppToolchestSection);
		await screen.findByText('App Toolchest 0.1.0 is running at http://localhost:8080.');
		expect(store.findAppToolchest).toHaveBeenCalledWith('http://localhost:8080');
		await fireEvent.click(await button('Connect'));
		expect(store.connectAppToolchest).toHaveBeenCalledWith(found);
	});

	it('looks again when opened, for one removed in MCP servers', async () => {
		render(AppToolchestSection);
		await screen.findByText('App Toolchest 0.1.0 is running at http://localhost:8080.');
		expect(store.checkAppToolchest).toHaveBeenCalled();
	});

	it('does not call an empty default address an error, but a typed one', async () => {
		store.findAppToolchest.mockRejectedValue(new Error('Nothing answers at http://hub.lan.'));
		render(AppToolchestSection);
		await screen.findByText('Nothing answers there yet.');
		expect(screen.queryByRole('alert')).toBeNull();
		await fireEvent.input(screen.getByLabelText('App Toolchest address'), {
			target: { value: 'hub.lan' }
		});
		await fireEvent.click(await button('Find'));
		expect((await screen.findByRole('alert')).textContent).toContain('Nothing answers at');
		expect(store.findAppToolchest).toHaveBeenLastCalledWith('hub.lan');
	});

	it('never offers to connect the address before the one typed', async () => {
		let answer: (probe: typeof found) => void = () => {};
		store.findAppToolchest.mockReturnValueOnce(new Promise((r) => (answer = r)));
		render(AppToolchestSection);
		await waitFor(() => expect(store.findAppToolchest).toHaveBeenCalled());
		const field = screen.getByLabelText('App Toolchest address');
		await fireEvent.input(field, { target: { value: 'hub.lan' } });
		// The first search answers only now, for the default address.
		answer(found);
		await waitFor(() =>
			expect((screen.getByRole('button', { name: 'Find' }) as HTMLButtonElement).disabled).toBe(
				false
			)
		);
		expect(screen.queryByRole('button', { name: 'Connect' })).toBeNull();
		expect((field as HTMLInputElement).value).toBe('hub.lan');
	});

	it('stops at a server set up for another address', async () => {
		store.findAppToolchest.mockResolvedValue({ ...found, otherAddress: 'http://hub.lan:8080' });
		render(AppToolchestSection);
		const alert = await screen.findByRole('alert');
		expect(alert.textContent).toContain('set up for http://hub.lan:8080');
		expect(screen.queryByRole('button', { name: 'Connect' })).toBeNull();
		store.findAppToolchest.mockResolvedValue({ ...found, mcpUrl: 'http://hub.lan:8080/mcp' });
		await fireEvent.click(await button('Use this address'));
		expect(store.findAppToolchest).toHaveBeenLastCalledWith('http://hub.lan:8080');
		await button('Connect');
	});

	it('asks before it trusts a certificate, and Cancel saves nothing', async () => {
		store.findAppToolchest.mockResolvedValue(own);
		render(AppToolchestSection);
		await screen.findByText('AB:CD');
		expect(screen.getByRole('link', { name: 'certificate page' }).getAttribute('href')).toBe(
			'https://hub.lan:8443/certificate'
		);
		expect(screen.queryByRole('button', { name: 'Connect' })).toBeNull();
		await fireEvent.click(await button('Cancel'));
		expect(screen.queryByText('AB:CD')).toBeNull();
		expect(store.connectAppToolchest).not.toHaveBeenCalled();
		await fireEvent.click(await button('Find'));
		await fireEvent.click(await button('Trust and connect'));
		expect(store.connectAppToolchest).toHaveBeenCalledWith(own);
	});

	it('shows both fingerprints when the certificate changed', async () => {
		store.offered = { ...own, certificate: { ...own.certificate, replaces: '01:23' } };
		showConnected('certificate_changed', 'https://hub.lan:8443');
		expect(screen.getByRole('status').textContent).toContain('Certificate changed');
		expect(screen.getByText('01:23')).toBeTruthy();
		expect(screen.getByText('AB:CD')).toBeTruthy();
		expect(store.trustNewCertificate).not.toHaveBeenCalled();
		const trust = await button('Trust and connect');
		await waitFor(() => expect((trust as HTMLButtonElement).disabled).toBe(false));
		await fireEvent.click(trust);
		expect(store.trustNewCertificate).toHaveBeenCalled();
	});

	it('says that a localhost server takes no sign-in from another computer', async () => {
		store.findAppToolchest.mockResolvedValue({ ...found, otherAddress: 'http://localhost:8080' });
		render(AppToolchestSection);
		const alert = await screen.findByRole('alert');
		expect(alert.textContent).toContain('only on its own computer');
		expect(alert.querySelector('a')?.href).toContain('/network');
		expect(screen.queryByRole('button', { name: 'Use this address' })).toBeNull();
	});

	it('offers a server added by hand as it is', async () => {
		store.byHand = { label: 'my hub' };
		render(AppToolchestSection);
		await screen.findByText(/Already in Settings → MCP servers as “my hub”/);
		await fireEvent.click(await button('Use it'));
		expect(store.adoptAppToolchest).toHaveBeenCalledWith(store.byHand, found);
		expect(store.connectAppToolchest).not.toHaveBeenCalled();
	});

	it('asks for the sign-in and says what to allow', async () => {
		showConnected('sign_in');
		expect(screen.getByRole('status').textContent).toContain('Sign in needed');
		expect(screen.getByText('Create new apps')).toBeTruthy();
		await fireEvent.click(await button('Sign in'));
		expect(store.signInAppToolchest).toHaveBeenCalled();
	});

	it.each([
		['offline', 'Offline', 'connection refused'],
		['too_old', 'Too old', 'Update App Toolchest'],
		['cannot_create', "Can't create apps", 'Connections page']
	])('%s says so and can be checked again', async (state, label, text) => {
		showConnected(state, undefined, state === 'offline' ? 'connection refused' : null);
		expect(screen.getByRole('status').textContent).toContain(label);
		expect(screen.getByText(new RegExp(text))).toBeTruthy();
		store.checkAppToolchest.mockClear();
		const again = await button('Check again');
		await waitFor(() => expect((again as HTMLButtonElement).disabled).toBe(false));
		await fireEvent.click(again);
		expect(store.checkAppToolchest).toHaveBeenCalled();
	});

	it('a connected one opens and disconnects', async () => {
		showConnected('ready', 'http://hub.lan:8080');
		expect(screen.getByRole('status').textContent).toContain('Connected');
		expect(screen.getByText('Traffic to this server is not encrypted.')).toBeTruthy();
		expect(screen.queryByRole('button', { name: 'Check again' })).toBeNull();
		await fireEvent.click(await button('Open App Toolchest'));
		expect(openInBrowser).toHaveBeenCalledWith('http://hub.lan:8080');
		await fireEvent.click(await button('Disconnect'));
		expect(store.disconnectAppToolchest).toHaveBeenCalled();
	});

	it('shows why something failed', async () => {
		store.connectAppToolchest.mockRejectedValueOnce(new Error('Only an admin can change this'));
		render(AppToolchestSection);
		await fireEvent.click(await button('Connect'));
		expect((await screen.findByRole('alert')).textContent).toContain('Only an admin');
	});

	it('looks for nothing in a session that may not connect one', () => {
		store.allowed = false;
		render(AppToolchestSection);
		expect(store.findAppToolchest).not.toHaveBeenCalled();
		expect(screen.queryByRole('textbox')).toBeNull();
	});
});
