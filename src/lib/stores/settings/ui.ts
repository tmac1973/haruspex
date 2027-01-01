// Theme, accent, UI scale, lean mode, startup notices, and prompt helpers.

import { getCurrentWebview } from '@tauri-apps/api/webview';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import type {
	AccentColor,
	AppSettings,
	DeferTools,
	JobKeepAwake,
	ThemeMode
} from '#lib/stores/settings/types.ts';
import { SETTINGS_KEY } from '#lib/stores/settings/defaults.ts';
import {
	commit,
	getLiveSettings,
	getSettings,
	reloadSettingsFromStorage,
	updateSettings
} from '#lib/stores/settings/state.ts';

export function applyTheme(theme?: ThemeMode): void {
	const mode = theme ?? getSettings().theme;
	const root = document.documentElement;
	root.removeAttribute('data-theme');
	if (mode === 'light') {
		root.setAttribute('data-theme', 'light');
	} else if (mode === 'dark') {
		root.setAttribute('data-theme', 'dark');
	}
}

/**
 * Stamp the accent-color choice onto the root element. Mirrors applyTheme:
 * the `data-accent` attribute selects the `--accent`/`--accent-contrast`
 * override block in +layout.svelte. Teal is the default token set, so it
 * uses no attribute.
 */
export function applyAccent(accent?: AccentColor): void {
	const value = accent ?? getSettings().accentColor;
	const root = document.documentElement;
	if (value === 'teal') {
		root.removeAttribute('data-accent');
	} else {
		root.setAttribute('data-accent', value);
	}
}

// ---- UI scale (browser-style zoom) ----

/** The browser zoom ladder — Ctrl/⌘ +/- walk it, Ctrl/⌘ 0 resets to 1. */
export const UI_SCALE_STEPS = [0.5, 0.67, 0.75, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2];

function closestScaleIndex(scale: number): number {
	let closest = 0;
	for (let i = 1; i < UI_SCALE_STEPS.length; i++) {
		if (Math.abs(UI_SCALE_STEPS[i] - scale) < Math.abs(UI_SCALE_STEPS[closest] - scale)) {
			closest = i;
		}
	}
	return closest;
}

/**
 * Apply the UI zoom factor to this webview. The engines expose a zoom API
 * but (outside WebView2) no built-in keybindings, so the layout's
 * Ctrl/⌘ +/-/0 handlers call this. setZoom is real full-content zoom —
 * WebKitGTK zoom-level on Linux, WKWebView pageZoom on macOS ≥ 11,
 * WebView2 ZoomFactor on Windows. If it rejects, fall back to CSS zoom.
 * A browser keeps its own zoom: this only clears any CSS zoom there.
 */
export function applyUiScale(scale?: number): void {
	const raw = scale ?? getSettings().uiScale;
	const value = typeof raw === 'number' && raw >= 0.5 && raw <= 2 ? raw : 1;
	const cssZoom = () => document.documentElement.style.setProperty('zoom', String(value));
	// A browser (Remote control) zooms the page itself with its own keys. CSS
	// zoom on the root would scale every 100vh/100dvh height too, so the
	// layout would grow past the window and hide the chat box.
	if (!isTauriRuntime()) {
		document.documentElement.style.removeProperty('zoom');
		return;
	}
	void getCurrentWebview().setZoom(value).catch(cssZoom);
}

/** Walk one step up (+1) or down (-1) the zoom ladder; persists + applies. */
export function stepUiScale(direction: 1 | -1): number {
	const idx = closestScaleIndex(getSettings().uiScale);
	const next = UI_SCALE_STEPS[Math.min(UI_SCALE_STEPS.length - 1, Math.max(0, idx + direction))];
	updateSettings({ uiScale: next });
	applyUiScale(next);
	return next;
}

export function resetUiScale(): void {
	updateSettings({ uiScale: 1 });
	applyUiScale(1);
}

/** The settings before and after a change made elsewhere. */
export interface SettingsChange {
	prev: AppSettings;
	next: AppSettings;
}

/**
 * Take the settings from storage, which another window or this one's follower
 * wrote, and show them: the theme, accent and zoom are on the page's root,
 * which nothing else updates.
 */
export function takeStoredSettings(): SettingsChange {
	const prev = getSettings();
	reloadSettingsFromStorage();
	const next = getSettings();
	if (prev.theme !== next.theme) applyTheme();
	if (prev.accentColor !== next.accentColor) applyAccent();
	if (prev.uiScale !== next.uiScale) applyUiScale();
	return { prev, next };
}

/**
 * A window's `storage` listener. Each window loads the settings once, so this
 * takes the changes another window writes. Null for anything else stored.
 */
export function followSettingsStorage(e: StorageEvent): SettingsChange | null {
	return e.key === SETTINGS_KEY ? takeStoredSettings() : null;
}

/** Settings → General → Keep the computer awake; an unknown value reads as the default. */
export function getJobKeepAwake(): JobKeepAwake {
	const v = getLiveSettings().jobKeepAwake;
	return v === 'all' || v === 'never' ? v : 'except-home';
}

/** Settings → General → Load tools when needed; an unknown value reads as Auto. */
export function getDeferTools(): DeferTools {
	const v = getSettings().deferTools;
	return v === 'on' || v === 'off' ? v : 'auto';
}

export function getLeanMode(): boolean {
	return getSettings().leanMode;
}

export function setLeanMode(on: boolean): void {
	if (getSettings().leanMode !== on) {
		commit({ ...getSettings(), leanMode: on });
	}
}

export function setLeanFileWrites(on: boolean): void {
	if (getSettings().leanFileWrites !== on) {
		commit({ ...getSettings(), leanFileWrites: on });
	}
}

/** Never suggest the full app for `modelId` again (`lean/nudges.ts`). */
export function markLeanHinted(modelId: string | null): void {
	if (!modelId || getSettings().leanHintedModels.includes(modelId)) return;
	commit({ ...getSettings(), leanHintedModels: [...getSettings().leanHintedModels, modelId] });
}
