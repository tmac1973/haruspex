import { persistItem } from '#lib/persist.ts';
import { getLiveSettings } from '#lib/stores/settings.ts';
import { mayUseShell } from '#lib/stores/sessionRole.svelte.ts';

export type ActiveTab = 'home' | 'chat' | 'notebooks' | 'jobs' | 'shell' | 'code';

const STORAGE_KEY = 'haruspex.activeTab';

/** The main tabs in TabBar order, as the Ctrl / ⌘ + digit shortcuts number them. */
export function mainTabs(): ActiveTab[] {
	return ['home', 'chat', 'notebooks', 'jobs', 'shell', 'code'];
}

/**
 * The tabs the window shows: Chat and Jobs alone in lean mode (Settings →
 * General → Lean mode), all six otherwise, less Home when Settings →
 * General → Home tab is off and less Notebooks when Settings → General →
 * Notebooks tab is off. `mainTabs` keeps its fixed order, so a
 * Ctrl / ⌘ + digit means the same tab in each.
 */
export function visibleTabs(): ActiveTab[] {
	const s = getLiveSettings();
	if (s.leanMode) return ['chat', 'jobs'];
	return mainTabs().filter(
		(t) =>
			(t !== 'home' || s.homeTab) &&
			(t !== 'notebooks' || s.notebooksTab) &&
			// On a server with users the shell is an admin's.
			(t !== 'shell' || mayUseShell())
	);
}

function load(): ActiveTab {
	try {
		const raw = localStorage.getItem(STORAGE_KEY);
		if (mainTabs().includes(raw as ActiveTab)) return raw as ActiveTab;
	} catch {
		// ignore
	}
	return 'chat';
}

let activeTab = $state<ActiveTab>(load());

/**
 * The tab on screen. A hidden tab (Home, Notebooks, Code or Shell in lean
 * mode, Home or Notebooks with its tab off) reads as Chat, but stays remembered: showing it
 * again goes back to it.
 */
export function getActiveTab(): ActiveTab {
	return visibleTabs().includes(activeTab) ? activeTab : 'chat';
}

/**
 * Show `tab`. In lean mode a request for Home, Code or Shell (the Tasks chip, open
 * in Shell, a code window coming back) shows Chat through `getActiveTab`,
 * and is kept for when lean mode is turned off.
 */
export function setActiveTab(tab: ActiveTab): void {
	activeTab = tab;
	try {
		persistItem(STORAGE_KEY, tab);
	} catch {
		// ignore
	}
}
