// Reactive AppSettings state and SQLite-backed persistence.

import { createSubscriber } from 'svelte/reactivity';
import { snapshot } from '#lib/utils/snapshot.ts';
import { hasLegacyRemote, migrateLegacyRemote } from '#lib/stores/savedServers.ts';
import type { AppSettings } from '#lib/stores/settings/types.ts';
import { SETTINGS_KEY, defaults } from '#lib/stores/settings/defaults.ts';
import { load } from '#lib/stores/settings/loader.ts';
import { persistDirtySections, resetSqliteSettings } from '#lib/stores/settings/sqliteSync.ts';

function save(prev: AppSettings | null, next: AppSettings): void {
	try {
		localStorage.setItem(SETTINGS_KEY, JSON.stringify(next));
	} catch {
		// ignore
	}
	persistDirtySections(
		prev as unknown as Record<string, unknown> | null,
		next as unknown as Record<string, unknown>
	);
}

let settings = load();

export function getSettings(): AppSettings {
	return settings;
}

// Tells `getLiveSettings` readers that `commit` replaced the settings.
let notifySettingsChanged = () => {};
const subscribeToSettings = createSubscriber((update) => {
	notifySettingsChanged = update;
	return () => {
		notifySettingsChanged = () => {};
	};
});

/**
 * `getSettings`, but a `$derived` or template that reads it re-runs when the
 * settings change. Opt-in: `getSettings` stays untracked, so an effect that
 * reads settings and then writes them can't loop.
 */
export function getLiveSettings(): AppSettings {
	subscribeToSettings();
	return settings;
}

/**
 * The single write path. Every mutation goes through here so the stored
 * object is always plain data, whatever the caller passed in.
 */
export function commit(next: AppSettings): void {
	if (next.inferenceBackend && hasLegacyRemote(next.inferenceBackend)) {
		next = { ...next, inferenceBackend: migrateLegacyRemote(next.inferenceBackend) };
	}
	const prev = settings;
	settings = snapshot(next);
	save(prev, settings);
	notifySettingsChanged();
}

/**
 * Read the settings again from storage. For a second window (a detached Code
 * window): each window loads them once, and without this one that later
 * wrote a setting would put back everything the main window changed since.
 */
export function reloadSettingsFromStorage(): void {
	settings = load();
	notifySettingsChanged();
}

export function updateSettings(partial: Partial<AppSettings>): void {
	commit({ ...settings, ...partial });
}

/** Reset all user-facing settings to defaults in memory, cache, and SQLite. */
export function resetSettings(): void {
	settings = snapshot(defaults);
	try {
		localStorage.removeItem(SETTINGS_KEY);
	} catch {
		// ignore
	}
	void resetSqliteSettings();
	notifySettingsChanged();
}
