/**
 * Client hooks.
 *
 * `init` runs before the app starts. It loads the saved keys every build
 * shares (`#lib/persist.ts`) and the settings. In the `e2e` Vite mode only, it replaces
 * Tauri's IPC with the fixture table in `#lib/e2e/installMocks`, so the UI
 * flows run in a plain browser. `import.meta.env.MODE` is a build-time
 * constant: in every other build the branch, and the import with it, is
 * removed — CI greps the production output to make sure. The same goes for
 * the hooks `scripts/drive.mjs` reads, which only a build made with
 * `VITE_HARUSPEX_E2E=1` (`e2e/app/build.mjs`) carries.
 */
import type { HandleClientError } from '@sveltejs/kit/hooks';
import {
	forwardConsoleToDebugLog,
	setInlineSecretsSource,
	startDebugLogFile
} from '#lib/debugLog.ts';
import { loadSavedItems, markSavedItemsLoaded } from '#lib/persist.ts';
import { errMessage } from '#lib/utils/error.ts';

/**
 * Log it, as SvelteKit does when no hook is given, and keep the message: what
 * this returns is what a `<svelte:boundary>` shows, and SvelteKit would put
 * "Internal Error" there. Its own errors (a 404) already have theirs.
 */
export const handleError: HandleClientError = (caught) => {
	console.error(caught.error);
	if (caught.kind === 'unknown') return { message: errMessage(caught.error) };
};

export async function init(): Promise<void> {
	forwardConsoleToDebugLog();
	if (import.meta.env.MODE === 'e2e') {
		const { installMocks } = await import('#lib/e2e/installMocks.ts');
		installMocks();
	} else {
		const { invoke } = await import('@tauri-apps/api/core');
		void startDebugLogFile(invoke);
	}
	// Keys shared by every build, into localStorage before any route (and the
	// stores it imports) loads. See persist.ts.
	await loadSavedItems({ markLoaded: false });
	// A browser asks its host for nothing before it knows who it is there:
	// a pairing link's code buys the cookie every other call needs.
	const { resolveSessionRole } = await import('#lib/stores/sessionRole.svelte.ts');
	await resolveSessionRole();
	const { hydrateSettingsFromSqlite } = await import('#lib/stores/settings/sqliteSync.ts');
	await hydrateSettingsFromSqlite();
	markSavedItemsLoaded();
	// Only now: importing the settings store loads the settings.
	const { inlineSecrets } = await import('#lib/engine/settings.ts');
	setInlineSecretsSource(inlineSecrets);
	if (import.meta.env.VITE_HARUSPEX_E2E === '1') {
		const { installDriveHooks } = await import('#lib/e2e/driveHooks.ts');
		installDriveHooks();
	}
}
