// Theme, accent, UI scale, lean mode, startup notices, and prompt helpers.

import { getCurrentWebview } from '@tauri-apps/api/webview';
import type {
	AccentColor,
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
 * WebView2 ZoomFactor on Windows. In browser dev mode (no Tauri) it
 * rejects; fall back to CSS zoom, which is close enough for dev.
 */
export function applyUiScale(scale?: number): void {
	const raw = scale ?? getSettings().uiScale;
	const value = typeof raw === 'number' && raw >= 0.5 && raw <= 2 ? raw : 1;
	void getCurrentWebview()
		.setZoom(value)
		.catch(() => {
			document.documentElement.style.setProperty('zoom', String(value));
		});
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

/**
 * A pop-out window's `storage` listener. Each window loads the settings once,
 * so this follows the changes another window writes, theme and accent among
 * them.
 */
export function followSettingsStorage(e: StorageEvent): void {
	if (e.key !== SETTINGS_KEY) return;
	reloadSettingsFromStorage();
	applyTheme();
	applyAccent();
}

export function getLegacyModelNoticeDismissed(): boolean {
	return getSettings().legacyModelNoticeDismissed;
}

export function setLegacyModelNoticeDismissed(dismissed: boolean): void {
	if (getSettings().legacyModelNoticeDismissed !== dismissed) {
		commit({ ...getSettings(), legacyModelNoticeDismissed: dismissed });
	}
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

/**
 * The IMAGES block. `drawn`: the turn has the image tools, so it is told a
 * picture it made is the answer's image.
 */
export function getIncludeImagesPrompt(opts: { lean?: boolean; drawn?: boolean } = {}): string {
	if (!getSettings().includeImages) return '';
	const drawn =
		opts.drawn && !opts.lean
			? '\n- A picture you drew, edited or upscaled is the image. Add no found ones unless the user asks.'
			: '';
	return `

IMAGES:
- Images add to a researched answer and never replace one: follow the SEARCH RULES first. Calling image_search is not research.
- When the answer is about something visual — a place, an animal, an object, a person, a plant, a building — add 1 to 3 images. Fewer is better.
- Do NOT include images for abstract or technical questions — code, maths, definitions, numbers, step-by-step instructions.
- Use an [Image: <url>] line from a fetched page, or the thumb_url from an image_search result. Never invent an image URL.
- Write each into the answer as ![short description](URL), right after the paragraph it illustrates. An image you do not write is never shown.${drawn}`;
}

export function getResponseFormatPrompt(): string {
	switch (getSettings().responseFormat) {
		case 'minimal':
			return 'Format your responses as plain text. Use short paragraphs. Do not use markdown formatting, tables, bullet points, or emojis.';
		case 'rich':
			return 'Format your responses using rich markdown. Use headings, bullet points, numbered lists, tables, bold, italic, and code blocks where appropriate. Use relevant emojis to make the response visually engaging and easy to scan.';
		case 'standard':
		default:
			return 'Format your responses using markdown where helpful (headings, bullet points, code blocks). Keep formatting clean and readable.';
	}
}
