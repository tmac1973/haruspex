import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import { __resetSessionRoleForTest, resolveSessionRole } from '#lib/stores/sessionRole.svelte.ts';
import { defaults, SETTINGS_KEY } from '#lib/stores/settings/defaults.ts';
import { followSettingsChangedElsewhere } from '#lib/stores/settings/followElsewhere.ts';
import { PAGE_ID } from '#lib/ipc/pageId.ts';
import { hydrateSettingsFromSqlite } from '#lib/stores/settings/sqliteSync.ts';
import {
	getSettings,
	reloadSettingsFromStorage,
	updateSettings
} from '#lib/stores/settings/state.ts';

type Values = Record<string, unknown>;

/** What the host holds, by section. */
let host: Record<string, Values>;
/** The commands the page sent, in order, and what it saved. */
let asked: string[];
let saved: { section: string; payload: Values; by?: string }[];
/** What the host does before it answers a command. */
let before: (cmd: string) => Promise<void> | void;
let stop: () => void;

/** An open page, signed in as `role`, that holds what the host does. */
async function open(role: Values = { scopes: { settings: true } }): Promise<void> {
	vi.stubGlobal('fetch', async (url: string, init?: RequestInit) => {
		if (url === '/api/v1/session') return Response.json({ role: 'owner', ...role });
		const cmd = url.split('/').at(-1)!;
		const args = JSON.parse(String(init?.body ?? '{}'));
		asked.push(cmd);
		if (cmd === 'settings_update_section') {
			await before(cmd);
			saved.push(args);
			host[args.section] = { ...host[args.section], ...args.payload };
			return Response.json(null);
		}
		if (cmd === 'settings_load_all')
			return Response.json({ schemaVersion: 1, sections: structuredClone(host) });
		// Read, and then changed before the answer arrives.
		const answer = { section: args.section, value: structuredClone(host[args.section] ?? null) };
		await before(cmd);
		return Response.json(answer);
	});
	__setTransportRuntimeForTest('browser');
	await resolveSessionRole();
	await hydrateSettingsFromSqlite();
	reloadSettingsFromStorage();
	asked = [];
	stop = followSettingsChangedElsewhere(false);
}

/** Someone else changes `section`. */
function change(section: string, values: Values, by = 'window'): void {
	host[section] = { ...host[section], ...values };
	__emitCoreEventForTest({ type: 'settingsChanged', section, by });
}

/** Another tab of this browser has written `values` to the storage they share. */
function storedByAnotherTab(values: Values): void {
	const stored = JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? '{}');
	localStorage.setItem(SETTINGS_KEY, JSON.stringify({ ...stored, ...values }));
}

const settle = () => new Promise((r) => setTimeout(r, 20));
const theme = () => document.documentElement.getAttribute('data-theme');

beforeEach(() => {
	(globalThis as { isTauri?: boolean }).isTauri = true;
	localStorage.clear();
	document.documentElement.removeAttribute('data-theme');
	host = { ui: { theme: 'dark', notebooksTab: true }, code: { codeMaxIterations: 30 } };
	asked = [];
	saved = [];
	before = () => {};
	__resetSessionRoleForTest();
});

afterEach(() => {
	stop();
	delete (globalThis as { isTauri?: boolean }).isTauri;
	vi.unstubAllGlobals();
	__setTransportRuntimeForTest(null);
	__resetSessionRoleForTest();
});

describe('an open page', () => {
	it('takes what the window changes, and shows it', async () => {
		await open();
		change('ui', { theme: 'light' });
		await vi.waitFor(() => expect(getSettings().theme).toBe('light'));
		expect(theme()).toBe('light');
		expect(getSettings().codeMaxIterations).toBe(30);
		expect(asked).toEqual(['settings_get_section']);
	});

	it("doesn't put back the old value with its own next change", async () => {
		await open();
		change('ui', { theme: 'light' });
		await vi.waitFor(() => expect(getSettings().theme).toBe('light'));
		updateSettings({ notebooksTab: false });
		await vi.waitFor(() => expect(saved).toHaveLength(1));
		expect(host.ui).toMatchObject({ theme: 'light', notebooksTab: false });
	});

	it('takes what another tab changed, which has stored it already', async () => {
		await open();
		storedByAnotherTab({ theme: 'light' });
		change('ui', { theme: 'light' }, 'another-page');
		await vi.waitFor(() => expect(getSettings().theme).toBe('light'));
		expect(theme()).toBe('light');
	});

	it('says which changes are its own, and leaves those', async () => {
		await open();
		updateSettings({ theme: 'light' });
		await vi.waitFor(() => expect(saved[0]).toMatchObject({ section: 'ui', by: PAGE_ID }));
		change('ui', {}, PAGE_ID);
		await settle();
		expect(asked).toEqual(['settings_update_section']);
	});

	it('saves its own change before it reads another', async () => {
		await open();
		let release = () => {};
		before = () => new Promise((done) => (release = done));
		updateSettings({ notebooksTab: false });
		change('code', { codeMaxIterations: 50 });
		await settle();
		expect(asked).toEqual(['settings_update_section']);
		before = () => {};
		release();
		await vi.waitFor(() => expect(getSettings().codeMaxIterations).toBe(50));
		expect(getSettings().notebooksTab).toBe(false);
	});

	it('keeps what is changed here while it reads, and reads again', async () => {
		await open();
		before = (cmd) => {
			if (cmd !== 'settings_get_section') return;
			before = () => {};
			updateSettings({ notebooksTab: false });
		};
		change('ui', { accentColor: 'violet' });
		await vi.waitFor(() => expect(asked.filter((c) => c.includes('get'))).toHaveLength(2));
		await settle();
		expect(getSettings().notebooksTab).toBe(false);
	});

	it('tries again when the change could not be read', async () => {
		await open();
		vi.useFakeTimers();
		try {
			let down = 2;
			before = (cmd) => {
				if (cmd === 'settings_get_section' && down-- > 0) throw new TypeError('Failed to fetch');
			};
			change('ui', { theme: 'light' });
			await vi.advanceTimersByTimeAsync(900);
			expect(getSettings().theme).toBe('dark');
			await vi.advanceTimersByTimeAsync(3_200);
			expect(getSettings().theme).toBe('light');
			await vi.advanceTimersByTimeAsync(60_000);
			expect(asked).toHaveLength(3);
		} finally {
			vi.useRealTimers();
		}
	});

	it('goes back to the defaults after a reset', async () => {
		await open();
		host = {};
		for (const section of ['ui', 'code'])
			__emitCoreEventForTest({ type: 'settingsChanged', section });
		await vi.waitFor(() =>
			expect(getSettings().codeMaxIterations).toBe(defaults.codeMaxIterations)
		);
		expect(getSettings().theme).toBe(defaults.theme);
	});

	it('reads everything again when it may have missed a change', async () => {
		await open();
		host.ui.theme = 'light';
		host.code.codeMaxIterations = 50;
		__emitCoreEventForTest({ type: 'resyncRequired', last_seq: 9 });
		await vi.waitFor(() => expect(getSettings().codeMaxIterations).toBe(50));
		expect(theme()).toBe('light');
		expect(asked).toEqual(['settings_load_all']);
	});
});

describe('a page that may not save', () => {
	it('keeps its own choice, and follows the rest', async () => {
		await open({ scopes: { settings: false } });
		updateSettings({ theme: 'light' });
		change('ui', { theme: 'system', notebooksTab: false });
		await vi.waitFor(() => expect(getSettings().notebooksTab).toBe(false));
		expect(getSettings().theme).toBe('light');
		expect(saved).toEqual([]);
	});

	it('keeps its own choice when another tab stored the host’s', async () => {
		await open({ scopes: { settings: false } });
		updateSettings({ theme: 'light' });
		storedByAnotherTab({ theme: 'system', notebooksTab: false });
		change('ui', { theme: 'system', notebooksTab: false });
		await vi.waitFor(() => expect(getSettings().notebooksTab).toBe(false));
		expect(getSettings().theme).toBe('light');
	});

	it("is a guest's, and asks for no settings", async () => {
		await open({ role: 'guest', conversation_id: 'c1', allowed_tools: [] });
		__emitCoreEventForTest({ type: 'resyncRequired', last_seq: 9 });
		await settle();
		expect(asked).toEqual([]);
	});
});
