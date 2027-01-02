/**
 * Settings changed elsewhere, followed by this window or page.
 *
 * Core says which section changed, and who changed it, with a
 * `settingsChanged` event: a window's own command says so, as does a save
 * over HTTP. Without this, a window or an open page kept the settings it
 * loaded until it started again. It showed the old values, acted on them,
 * and, since a section is saved whole, put them back with its next change.
 *
 * So each one reads the changed section again, unless the change was its
 * own. The windows follow each other through the storage they share instead
 * (`followSettingsStorage`), which tells them at once. The main window also
 * does to the local server what the change asks, as Settings → Inference does
 * when the change is made here: start or stop it on a switch between local
 * and remote, and restart it for another model, context size or server option
 * ([`inferenceActions`]).
 */
import { PAGE_ID } from '#lib/ipc/pageId.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { logDebug } from '#lib/debugLog.ts';
import { errMessage } from '#lib/utils/error.ts';
import type { SettingsSection } from '#lib/ipc/gen/SettingsSection.ts';
import {
	registerCoreEventListener,
	registerResyncListener
} from '#lib/stores/coreEventBridge.svelte.ts';
import { getSessionRole } from '#lib/stores/sessionRole.svelte.ts';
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
import {
	FRONTEND_SECTIONS,
	mergeServed,
	readLocalSettingsObject,
	settingsSaved,
	type FrontendSettingsSection
} from '#lib/stores/settings/sqliteSync.ts';
import { getSettings } from '#lib/stores/settings/state.ts';
import {
	followSettingsStorage,
	takeStoredSettings,
	type SettingsChange
} from '#lib/stores/settings/ui.ts';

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

type Section = Record<string, unknown>;

const isObject = (v: unknown): v is Section =>
	typeof v === 'object' && v !== null && !Array.isArray(v);

/**
 * The section's settings from `settings_get_section`'s answer: the Tauri
 * command gives the section itself, core over HTTP wraps it as
 * `{ section, value }`. Empty when none are saved, as after a reset; null
 * for an answer that is neither.
 */
export function sectionValue(got: unknown): Section | null {
	const value =
		isObject(got) && typeof got.section === 'string' && 'value' in got ? got.value : got;
	if (value === null || value === undefined) return {};
	return isObject(value) ? value : null;
}

/**
 * What `read` finds in core, into this window's or page's settings. Returns
 * them before and after, or null when nothing was read.
 *
 * What was changed here goes first: it is saved before the reading, and a
 * change made during it means reading again. Another window, or another tab of
 * this browser, may have stored the same change already: this one still has to
 * take it.
 */
async function follow(
	read: () => Promise<Partial<Record<FrontendSettingsSection, Section>> | null>
): Promise<SettingsChange | null> {
	for (;;) {
		await settingsSaved();
		const prev = getSettings();
		const served = await read();
		if (!served) return null;
		if (getSettings() !== prev) continue;
		const stored = readLocalSettingsObject(SETTINGS_KEY);
		const merged = mergeServed(stored, served, { ...prev });
		if (!Object.keys({ ...stored, ...merged }).every((key) => same(stored[key], merged[key]))) {
			try {
				localStorage.setItem(SETTINGS_KEY, JSON.stringify(merged));
			} catch {
				return null;
			}
		}
		return takeStoredSettings();
	}
}

/** Read `section` again from core; null for one a page doesn't hold. */
export async function reloadSection(section: string): Promise<SettingsChange | null> {
	if (!FRONTEND_SECTIONS.has(section)) return null;
	return follow(async () => {
		const value = sectionValue(
			await rpc.settings_get_section({ section: section as SettingsSection })
		);
		return value && { [section]: value };
	});
}

/** Read every section again, when changes may have been missed. */
export async function reloadAllSections(): Promise<SettingsChange | null> {
	return follow(async () => {
		const { sections } = await rpc.settings_load_all();
		return Object.fromEntries([...FRONTEND_SECTIONS].map((s) => [s, sections[s] ?? {}]));
	});
}

/** How long to wait before each new try, when a changed section can't be read. */
const RETRY_MS = [1_000, 3_000, 10_000, 30_000];

/** Who a change made here is from, in core's event (`CoreEvent::BY_WINDOW`). */
const me = () => (isTauriRuntime() ? 'window' : PAGE_ID);

/**
 * Follow settings changed elsewhere. `main`: also apply an inference change
 * to the local server, which only the main window runs.
 */
export function followSettingsChangedElsewhere(main: boolean): () => void {
	// One at a time, in the order they changed.
	let queue = Promise.resolve();
	const retries = new Set<ReturnType<typeof setTimeout>>();
	const apply = async (changed: SettingsChange | null): Promise<void> => {
		if (main && changed) await applyInferenceActions(inferenceActions(changed.prev, changed.next));
	};
	const read = (what: string, reload: () => Promise<SettingsChange | null>, failed = 0): void => {
		// Only the owner's page has settings; a guest's hears of a resync too.
		if (getSessionRole().status !== 'owner') return;
		queue = queue
			.then(async () => apply(await reload()))
			.catch((e: unknown) => {
				logDebug('settings', `could not follow a change to ${what} made elsewhere`, {
					error: errMessage(e)
				});
				// The network may be gone for a moment, and the change is told once.
				if (failed >= RETRY_MS.length) return;
				const retry = setTimeout(() => {
					retries.delete(retry);
					read(what, reload, failed + 1);
				}, RETRY_MS[failed]);
				retries.add(retry);
			});
	};
	// A device's change too, when another window read it first and stored it.
	const onStorage = (e: StorageEvent): void => {
		const changed = followSettingsStorage(e);
		if (!changed) return;
		queue = queue
			.then(() => apply(changed))
			.catch((e: unknown) =>
				logDebug('settings', "could not apply another window's change", { error: errMessage(e) })
			);
	};
	if (isTauriRuntime()) window.addEventListener('storage', onStorage);
	const stops = [
		() => window.removeEventListener('storage', onStorage),
		registerCoreEventListener((event: CoreEvent) => {
			if (event.type !== 'settingsChanged' || event.by === me()) return;
			const { section } = event;
			read(section, () => reloadSection(section));
		}),
		// A phone that slept, or a server that started again: events were missed.
		registerResyncListener(() => read('settings', reloadAllSections))
	];
	return () => {
		stops.forEach((stop) => stop());
		retries.forEach((retry) => clearTimeout(retry));
	};
}
