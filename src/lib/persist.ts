/**
 * The webview's saved keys, shared by every build of the app: the active tab,
 * window positions and the like. Not the settings, which are in the database
 * (`stores/settings/sqliteSync.ts`).
 *
 * `localStorage` is per origin, and a dev build (`http://localhost:1420`) and
 * a packaged one (`tauri://localhost`, `http://tauri.localhost` on Windows)
 * are different origins — so each used to keep its own. The real
 * store is now a file in the app data directory (`webview_store.rs`).
 *
 * {@link loadSavedItems} copies that file into `localStorage`. The client
 * `init` hook (`src/hooks.client.ts`) awaits it before SvelteKit loads any
 * route, so the stores the routes import can keep reading `localStorage`
 * synchronously. (Not a top-level await here: a module that awaits, inside
 * the stores' import cycles, lets the bundle run modules out of order.)
 * Writes go through {@link persistItem} and {@link forgetItem}, which update
 * both ({@link loadJson} and {@link saveJson} for a JSON value). On the first
 * launch after this shipped there is no file yet, and the window starts it
 * from its own `localStorage`.
 *
 * Outside Tauri (unit tests, the e2e browser before its mocks) it does
 * nothing beyond `localStorage`.
 */
import { invoke } from '@tauri-apps/api/core';

/** `isTauri()` from `@tauri-apps/api/core`, read directly: many unit tests
 *  mock that module without it. */
function isTauri(): boolean {
	return (globalThis as { isTauri?: boolean }).isTauri === true;
}

/** Every saved key starts with this; the Rust side refuses anything else. */
const PREFIX = 'haruspex';

/**
 * The settings (`SETTINGS_KEY`), which {@link apply} leaves as they are. The
 * file may still have a copy from before they moved to the database. Every
 * window follows this `localStorage`, and an editor, preview or print window
 * may not read the database: an old copy put here as one opened stayed, and
 * the main window took it.
 */
const SETTINGS_KEY = 'haruspex-settings';

/** Long enough for a cold disk, short enough that a wedged backend can't
 *  hold the window blank: past it the window runs on `localStorage`. */
const LOAD_TIMEOUT_MS = 5000;

type Items = Record<string, string>;

function localItems(): Items {
	const items: Items = {};
	for (let i = 0; i < localStorage.length; i++) {
		const key = localStorage.key(i);
		if (key?.startsWith(PREFIX)) items[key] = localStorage.getItem(key) ?? '';
	}
	return items;
}

/** Make this origin's `localStorage` hold exactly `items` for our keys, bar the settings. */
function apply(items: Items): void {
	for (const key of Object.keys(localItems())) {
		if (key !== SETTINGS_KEY && !(key in items)) localStorage.removeItem(key);
	}
	for (const [key, value] of Object.entries(items)) {
		if (key === SETTINGS_KEY) continue;
		if (localStorage.getItem(key) !== value) localStorage.setItem(key, value);
	}
}

async function hydrate(): Promise<void> {
	if (!isTauri()) return;
	let timer: ReturnType<typeof setTimeout> | undefined;
	const timeout = new Promise<never>((_, reject) => {
		timer = setTimeout(() => reject(new Error('timed out')), LOAD_TIMEOUT_MS);
	});
	try {
		const load = async () => {
			const stored = await invoke<Items | null>('webview_store_load');
			return stored ?? (await invoke<Items>('webview_store_seed', { items: localItems() }));
		};
		apply(await Promise.race([load(), timeout]));
	} catch (e) {
		console.warn('Saved keys could not be read; using this build’s own copy:', e);
	} finally {
		clearTimeout(timer);
	}
}

/**
 * Snapshot what this page started from, before any store changes it: the
 * real-app tests' seeding (`e2e/app/storage.mjs`) checks it got what was seeded.
 */
export function markSavedItemsLoaded(): void {
	(globalThis as { __haruspexSavedLoaded?: Items }).__haruspexSavedLoaded = localItems();
}

/** Copy the shared file into `localStorage`. Called once, by the `init` hook. */
export async function loadSavedItems(options?: { markLoaded?: boolean }): Promise<void> {
	await hydrate();
	if (options?.markLoaded !== false) {
		markSavedItemsLoaded();
	}
}

// Writes waiting for the file, newest value per key; null removes the key.
const pending = new Map<string, string | null>();
let flushing = false;
let warned = false;

async function flush(): Promise<void> {
	if (flushing) return;
	flushing = true;
	try {
		// One at a time, in order, so an older value can never land last.
		while (pending.size > 0) {
			const [key, value] = pending.entries().next().value as [string, string | null];
			pending.delete(key);
			try {
				await invoke('webview_store_set', { key, value });
			} catch (e) {
				if (!warned) console.warn('Saving settings to disk failed:', e);
				warned = true;
			}
		}
	} finally {
		flushing = false;
	}
}

function queue(key: string, value: string | null): void {
	if (!isTauri()) return;
	pending.set(key, value);
	void flush();
}

/** `localStorage.setItem`, kept for every build. Throws as `setItem` does. */
export function persistItem(key: string, value: string): void {
	queue(key, value);
	localStorage.setItem(key, value);
}

/** `localStorage.removeItem`, for every build. */
export function forgetItem(key: string): void {
	queue(key, null);
	localStorage.removeItem(key);
}

/**
 * A saved JSON value: what `parse` makes of it, or `fallback` when it is
 * missing, isn't JSON, or `parse` refuses it (null).
 */
export function loadJson<T>(key: string, parse: (value: unknown) => T | null, fallback: T): T {
	try {
		const raw = localStorage.getItem(key);
		if (raw == null) return fallback;
		return parse(JSON.parse(raw)) ?? fallback;
	} catch {
		return fallback;
	}
}

/** For {@link loadJson}: any non-null object, as `T`. */
export function asObject<T extends object>(value: unknown): T | null {
	return value && typeof value === 'object' && !Array.isArray(value) ? (value as T) : null;
}

/**
 * Save `value` as JSON for every build. Best effort: false when storage
 * refused it (full, or disabled), which callers treat as "not kept".
 */
export function saveJson(key: string, value: unknown): boolean {
	try {
		persistItem(key, JSON.stringify(value));
		return true;
	} catch {
		return false;
	}
}
