import { afterEach, describe, it, expect, vi, beforeEach } from 'vitest';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';

const mocks = vi.hoisted(() => ({
	getSection: vi.fn(),
	listeners: [] as ((event: CoreEvent, seq: number) => void)[],
	server: {
		cancelPendingRestart: vi.fn(),
		enterRemoteMode: vi.fn(),
		exitRemoteMode: vi.fn(),
		getServerState: vi.fn(() => ({ status: 'ready' })),
		resolveActiveModelPath: vi.fn(async () => '/models/b.gguf'),
		restartServerWhenIdle: vi.fn<(path: string, ctx: number, reason: string) => Promise<void>>(
			async () => {}
		),
		startServer: vi.fn(async () => {}),
		stopServer: vi.fn(async () => {})
	}
}));

vi.mock('#lib/ipc/rpc.ts', () => ({ rpc: { settings_get_section: mocks.getSection } }));
vi.mock('#lib/stores/coreEventBridge.svelte.ts', () => ({
	registerCoreEventListener: (l: (event: CoreEvent, seq: number) => void) => {
		mocks.listeners.push(l);
		return () => {};
	},
	registerResyncListener: () => () => {}
}));
vi.mock('#lib/stores/llamaServer.svelte.ts', () => mocks.server);

import {
	applyInferenceActions,
	followSettingsChangedElsewhere,
	inferenceActions,
	reloadSection,
	sectionValue
} from '#lib/stores/settings/followElsewhere.ts';
import { defaults, SETTINGS_KEY } from '#lib/stores/settings/defaults.ts';
import { partitionSettings } from '#lib/stores/settings/sqliteSync.ts';
import {
	getSettings,
	reloadSettingsFromStorage,
	updateSettings
} from '#lib/stores/settings/state.ts';
import type { AppSettings } from '#lib/stores/settings/types.ts';

const base: AppSettings = structuredClone(defaults);
const local = (over: Partial<AppSettings> = {}): AppSettings => ({
	...base,
	inferenceBackend: { ...base.inferenceBackend, mode: 'local' },
	...over
});
const remote = (url = 'http://box:3000', model = 'm'): AppSettings => ({
	...base,
	inferenceBackend: {
		...base.inferenceBackend,
		mode: 'remote',
		remoteBaseUrl: url,
		remoteModelId: model
	}
});

let stop: () => void;
/** This window follows the others, as the layout has it do. */
function follow(main: boolean): void {
	stop = followSettingsChangedElsewhere(main);
}

beforeEach(() => {
	stop = () => {};
	localStorage.clear();
	reloadSettingsFromStorage();
	mocks.getSection.mockReset();
	mocks.listeners.length = 0;
	for (const fn of Object.values(mocks.server)) fn.mockClear();
	mocks.server.getServerState.mockReturnValue({ status: 'ready' });
});

afterEach(() => stop());

describe('what an inference change asks of the server', () => {
	it('switches between local and remote', () => {
		expect(inferenceActions(local(), remote())).toEqual([
			{ kind: 'toRemote', baseUrl: 'http://box:3000', modelId: 'm' }
		]);
		expect(inferenceActions(remote(), local())).toEqual([{ kind: 'toLocal' }]);
	});

	it('follows a new remote server or model, and nothing else in remote mode', () => {
		expect(inferenceActions(remote(), remote('http://box:3000', 'n'))).toEqual([
			{ kind: 'remoteTarget', baseUrl: 'http://box:3000', modelId: 'n' }
		]);
		expect(inferenceActions(remote(), { ...remote(), contextSize: 9999 })).toEqual([]);
	});

	it('restarts the local server for a setting it reads at start, with the reason', () => {
		expect(inferenceActions(local(), local({ activeLocalModelFilename: 'b.gguf' }))).toEqual([
			{ kind: 'restart', reason: 'model' }
		]);
		expect(inferenceActions(local(), local({ contextSize: base.contextSize * 2 }))).toEqual([
			{ kind: 'restart', reason: 'context' }
		]);
		expect(inferenceActions(local(), local({ localParallelSlots: 4 }))).toEqual([
			{ kind: 'restart', reason: 'parallel' }
		]);
	});

	it('leaves the server alone for a setting it doesn’t read', () => {
		expect(inferenceActions(local(), local({ thinkingEnabled: !base.thinkingEnabled }))).toEqual(
			[]
		);
		expect(inferenceActions(local(), local({ mtpEnabled: !base.mtpEnabled }))).toEqual([]);
	});
});

describe('applying it', () => {
	it('stops the local server and shows the remote one', async () => {
		await applyInferenceActions([{ kind: 'toRemote', baseUrl: 'http://box:3000', modelId: 'm' }]);
		expect(mocks.server.cancelPendingRestart).toHaveBeenCalled();
		expect(mocks.server.stopServer).toHaveBeenCalled();
		expect(mocks.server.enterRemoteMode).toHaveBeenCalledWith('http://box:3000', 'm');
	});

	it('starts the active model on a switch back to local', async () => {
		await applyInferenceActions([{ kind: 'toLocal' }]);
		expect(mocks.server.exitRemoteMode).toHaveBeenCalled();
		expect(mocks.server.startServer).toHaveBeenCalledWith(
			'/models/b.gguf',
			getSettings().contextSize
		);
	});

	it('restarts a running server when idle, and a stopped one only for a new model', async () => {
		await applyInferenceActions([{ kind: 'restart', reason: 'context' }]);
		expect(mocks.server.restartServerWhenIdle).toHaveBeenCalledWith(
			'/models/b.gguf',
			getSettings().contextSize,
			'context'
		);
		mocks.server.restartServerWhenIdle.mockClear();
		mocks.server.getServerState.mockReturnValue({ status: 'stopped' });
		await applyInferenceActions([{ kind: 'restart', reason: 'kv' }]);
		expect(mocks.server.restartServerWhenIdle).not.toHaveBeenCalled();
		await applyInferenceActions([{ kind: 'restart', reason: 'model' }]);
		expect(mocks.server.restartServerWhenIdle).toHaveBeenCalled();
	});
});

describe('reading a changed section again', () => {
	it('takes the section’s values and keeps the rest', async () => {
		localStorage.setItem(SETTINGS_KEY, JSON.stringify({ theme: 'dark', contextSize: 65536 }));
		reloadSettingsFromStorage();
		mocks.getSection.mockResolvedValue({ contextSize: 131072 });
		const changed = await reloadSection('inference');
		expect(mocks.getSection).toHaveBeenCalledWith({ section: 'inference' });
		expect(changed?.prev.contextSize).toBe(65536);
		expect(getSettings().contextSize).toBe(131072);
		expect(getSettings().theme).toBe('dark');
	});

	it('reads the section as the window’s command gives it, or wrapped as HTTP does', () => {
		expect(sectionValue({ contextSize: 1 })).toEqual({ contextSize: 1 });
		expect(sectionValue({ section: 'inference', value: { contextSize: 2 } })).toEqual({
			contextSize: 2
		});
		// No settings saved there, as after a reset.
		expect(sectionValue({ section: 'inference', value: null })).toEqual({});
		expect(sectionValue(null)).toEqual({});
		expect(sectionValue([1])).toBeNull();
	});

	it('ignores a section no window holds', async () => {
		expect(await reloadSection('owner_tls')).toBeNull();
		expect(mocks.getSection).not.toHaveBeenCalled();
	});
});

describe('following another device', () => {
	it('the main window reloads the section and applies it to the server', async () => {
		localStorage.setItem(SETTINGS_KEY, JSON.stringify({ contextSize: 65536 }));
		reloadSettingsFromStorage();
		mocks.getSection.mockResolvedValue({ contextSize: 131072 });
		follow(true);
		mocks.listeners[0]({ type: 'settingsChanged', section: 'inference' }, 1);
		await vi.waitFor(() => expect(mocks.server.restartServerWhenIdle).toHaveBeenCalled());
		expect(mocks.server.restartServerWhenIdle.mock.calls[0][2]).toBe('context');
	});

	it('leaves what a window changed, which went through Tauri', async () => {
		follow(true);
		mocks.listeners[0]({ type: 'settingsChanged', section: 'inference', by: 'window' }, 1);
		await new Promise((done) => setTimeout(done, 0));
		expect(mocks.getSection).not.toHaveBeenCalled();
	});

	it('another window only reloads', async () => {
		mocks.getSection.mockResolvedValue({ contextSize: 131072 });
		follow(false);
		mocks.listeners[0]({ type: 'settingsChanged', section: 'inference' }, 1);
		await vi.waitFor(() => expect(getSettings().contextSize).toBe(131072));
		expect(mocks.server.restartServerWhenIdle).not.toHaveBeenCalled();
	});
});

describe('following another window', () => {
	/** Another window changes `values`: it stores them, and the others are told. */
	function changedInAnotherWindow(values: Partial<AppSettings>): void {
		localStorage.setItem(SETTINGS_KEY, JSON.stringify({ ...getSettings(), ...values }));
		window.dispatchEvent(new StorageEvent('storage', { key: SETTINGS_KEY }));
	}

	it('the main window takes what a pop-out changes, and doesn’t put it back', () => {
		follow(true);
		changedInAnotherWindow({ shellSidebarWidth: 611, theme: 'light' });
		expect(getSettings().shellSidebarWidth).toBe(611);
		expect(document.documentElement.getAttribute('data-theme')).toBe('light');
		updateSettings({ shellMaxIterations: 33 });
		expect(JSON.parse(localStorage.getItem(SETTINGS_KEY)!)).toMatchObject({
			shellSidebarWidth: 611,
			shellMaxIterations: 33
		});
	});

	it('the main window applies a device’s change that a pop-out stored first', async () => {
		follow(true);
		changedInAnotherWindow({ contextSize: 131072 });
		mocks.getSection.mockResolvedValue(
			partitionSettings(JSON.parse(localStorage.getItem(SETTINGS_KEY)!)).inference
		);
		mocks.listeners[0]({ type: 'settingsChanged', section: 'inference' }, 1);
		await vi.waitFor(() => expect(mocks.server.restartServerWhenIdle).toHaveBeenCalled());
		await vi.waitFor(() => expect(mocks.getSection).toHaveBeenCalled());
		await new Promise((done) => setTimeout(done, 0));
		expect(mocks.server.restartServerWhenIdle).toHaveBeenCalledTimes(1);
	});

	it('a pop-out follows too, and leaves the server to the main window', async () => {
		follow(false);
		changedInAnotherWindow({ contextSize: 131072 });
		expect(getSettings().contextSize).toBe(131072);
		await new Promise((done) => setTimeout(done, 0));
		expect(mocks.server.restartServerWhenIdle).not.toHaveBeenCalled();
	});

	it('leaves anything else in the storage, and stops when asked', () => {
		follow(true);
		const before = getSettings();
		window.dispatchEvent(new StorageEvent('storage', { key: 'haruspex-other' }));
		expect(getSettings()).toBe(before);
		stop();
		changedInAnotherWindow({ shellSidebarWidth: 611 });
		expect(getSettings()).toBe(before);
	});
});
