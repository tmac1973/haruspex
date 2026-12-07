/**
 * Settings another device changed, followed by this window.
 *
 * A browser on Remote control saves a section through core
 * (`settings_update_section` over HTTP), and core says so with a
 * `settingsChanged` event. This window's own saves go through Tauri and say
 * nothing, so every such event is someone else's change. Without this, the
 * window kept the settings it loaded until it restarted: it showed the old
 * values, and acted on them.
 *
 * So each desktop window reads the changed section again. The main window
 * also does to the local server what the change asks, as Settings → Inference
 * does when the change is made here: start or stop it on a switch between
 * local and remote, and restart it for another model, context size or
 * server option ([`inferenceActions`]).
 */
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { logDebug } from '#lib/debugLog.ts';
import { errMessage } from '#lib/utils/error.ts';
import { registerCoreEventListener } from '#lib/stores/coreEventBridge.svelte.ts';
import {
	cancelPendingRestart,
	enterRemoteMode,
	exitRemoteMode,
	getServerState,
	resolveActiveModelPath,
	restartServerWhenIdle,
	startServer,
	stopServer,
	type RestartReason
} from '#lib/stores/llamaServer.svelte.ts';
import type { AppSettings } from '#lib/stores/settings/types.ts';
import { SETTINGS_KEY } from '#lib/stores/settings/defaults.ts';
import { getSettings, reloadSettingsFromStorage } from '#lib/stores/settings/state.ts';

/** The sections a window holds (`sqliteSync.ts`). */
const WINDOW_SECTIONS = new Set([
	'inference',
	'ui',
	'integrations',
	'media',
	'cameras',
	'remote',
	'code',
	'shell'
]);

/** What a change to the inference settings asks of the local server. */
export type InferenceAction =
	| { kind: 'toRemote'; baseUrl: string; modelId: string }
	| { kind: 'toLocal' }
	| { kind: 'remoteTarget'; baseUrl: string; modelId: string }
	| { kind: 'restart'; reason: RestartReason };

/**
 * The server settings that need a restart to take effect, with the reason
 * the restart banner shows. Multi-token prediction waits for the next
 * restart, as it does when changed here.
 */
const RESTART_ON: [keyof AppSettings, RestartReason][] = [
	['activeLocalModelFilename', 'model'],
	['contextSize', 'context'],
	['kvCacheQuant', 'kv'],
	['localParallelSlots', 'parallel'],
	['visionProjectorInSystemRam', 'projector'],
	['allowSpillToSystemRam', 'memory'],
	['llamaServerExtraArgs', 'arguments']
];

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

/** What `next` asks of the server that `prev` didn't: at most one action. */
export function inferenceActions(prev: AppSettings, next: AppSettings): InferenceAction[] {
	const was = prev.inferenceBackend;
	const now = next.inferenceBackend;
	const remote = now.mode === 'remote' && Boolean(now.remoteBaseUrl);
	if (was.mode !== now.mode) {
		if (remote)
			return [{ kind: 'toRemote', baseUrl: now.remoteBaseUrl, modelId: now.remoteModelId }];
		return now.mode === 'local' ? [{ kind: 'toLocal' }] : [];
	}
	if (now.mode === 'remote') {
		if (
			remote &&
			(was.remoteBaseUrl !== now.remoteBaseUrl || was.remoteModelId !== now.remoteModelId)
		) {
			return [{ kind: 'remoteTarget', baseUrl: now.remoteBaseUrl, modelId: now.remoteModelId }];
		}
		return [];
	}
	for (const [key, reason] of RESTART_ON) {
		if (!same(prev[key], next[key])) return [{ kind: 'restart', reason }];
	}
	return [];
}

/** Do what `actions` ask, as Settings → Inference does for a change made here. */
export async function applyInferenceActions(actions: InferenceAction[]): Promise<void> {
	for (const action of actions) {
		switch (action.kind) {
			case 'toRemote':
				cancelPendingRestart();
				await stopServer().catch((e: unknown) =>
					console.warn('settings from elsewhere: stopping the local server failed:', errMessage(e))
				);
				enterRemoteMode(action.baseUrl, action.modelId);
				break;
			case 'remoteTarget':
				enterRemoteMode(action.baseUrl, action.modelId);
				break;
			case 'toLocal': {
				exitRemoteMode();
				const path = await resolveActiveModelPath();
				if (path) await startServer(path, getSettings().contextSize);
				break;
			}
			case 'restart': {
				// A model switch restarts whatever state the server is in, as
				// picking a model here does; the other options wait for the
				// next start when it isn't running.
				const status = getServerState().status;
				if (action.reason !== 'model' && status !== 'ready' && status !== 'starting') break;
				const path = await resolveActiveModelPath();
				if (path) await restartServerWhenIdle(path, getSettings().contextSize, action.reason);
				break;
			}
		}
	}
}

/** The window's stored settings, as the loader reads them. */
function storedObject(): Record<string, unknown> {
	try {
		const raw = localStorage.getItem(SETTINGS_KEY);
		const parsed: unknown = raw ? JSON.parse(raw) : {};
		return parsed && typeof parsed === 'object' ? (parsed as Record<string, unknown>) : {};
	} catch {
		return {};
	}
}

const isObject = (v: unknown): v is Record<string, unknown> =>
	typeof v === 'object' && v !== null && !Array.isArray(v);

/**
 * The section's settings from `settings_get_section`'s answer. The Tauri
 * command gives the section itself; over HTTP core wraps it as
 * `{ section, value }`. Null when there is none.
 */
export function sectionValue(got: unknown): Record<string, unknown> | null {
	if (!isObject(got)) return null;
	if (typeof got.section === 'string' && 'value' in got) {
		return isObject(got.value) ? got.value : null;
	}
	return got;
}

/**
 * Read `section` again from SQLite into this window's settings. Returns the
 * settings before and after, or null when nothing was read.
 */
export async function reloadSection(
	section: string
): Promise<{ prev: AppSettings; next: AppSettings } | null> {
	if (!WINDOW_SECTIONS.has(section)) return null;
	const got = await rpc.settings_get_section({
		section: section as Parameters<typeof rpc.settings_get_section>[0]['section']
	});
	const value = sectionValue(got);
	if (!value) return null;
	const prev = getSettings();
	try {
		localStorage.setItem(SETTINGS_KEY, JSON.stringify({ ...storedObject(), ...value }));
	} catch {
		return null;
	}
	reloadSettingsFromStorage();
	return { prev, next: getSettings() };
}

/**
 * Follow settings another device changes. `main`: also apply an inference
 * change to the local server, which only the main window runs.
 */
export function followSettingsChangedElsewhere(main: boolean): () => void {
	if (!isTauriRuntime()) return () => {};
	// One section at a time, in the order they changed.
	let queue = Promise.resolve();
	return registerCoreEventListener((event: CoreEvent) => {
		if (event.type !== 'settingsChanged') return;
		const { section } = event;
		queue = queue
			.then(async () => {
				const changed = await reloadSection(section);
				if (main && changed && section === 'inference') {
					await applyInferenceActions(inferenceActions(changed.prev, changed.next));
				}
			})
			.catch((e: unknown) =>
				logDebug('settings', `could not follow a change to ${section} made elsewhere`, {
					error: errMessage(e)
				})
			);
	});
}
