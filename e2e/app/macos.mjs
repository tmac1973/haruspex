/**
 * The e2e build on macOS. Apple ships no WebDriver for WKWebView, so there
 * the build carries one of its own (tauri-plugin-wdio-webdriver): the app is
 * launched directly, and a session attaches to its window. Shared by the
 * specs (`wdio.conf.mjs`) and the driver (`scripts/drive/app.mjs`).
 */
import { spawnSync } from 'node:child_process';
import { E2E_ID } from './paths.mjs';

export const isMac = process.platform === 'darwin';

/** The app is already running; the session attaches to its main window. */
export const MAC_CAPABILITIES = { 'wdio:tauriServiceOptions': { windowLabel: 'main' } };

/** The environment that makes the app's own WebDriver listen on `port`. */
export const webDriverEnv = (port) => ({ TAURI_WEBDRIVER_PORT: String(port) });

/**
 * The e2e build's own Keychain entries (the service is its identifier;
 * secrets.rs). Every build is signed afresh, and macOS asks before a binary
 * reads an entry another one saved: a prompt nobody answers, and a hung run.
 */
export function forgetKeychainEntries() {
	for (let i = 0; i < 100; i++) {
		const { status } = spawnSync('security', ['delete-generic-password', '-s', E2E_ID], {
			stdio: 'ignore'
		});
		if (status !== 0) return;
	}
}

/** Resolves once the WebDriver of `app` (its process) answers, or throws after `ms`. */
export async function webDriverUp(app, port, ms = 60_000) {
	const end = Date.now() + ms;
	while (Date.now() < end) {
		if (app.exitCode !== null)
			throw new Error(`the app exited (${app.exitCode}) before its WebDriver started`);
		try {
			const res = await fetch(`http://127.0.0.1:${port}/status`);
			if (res.ok) return;
		} catch {
			// Not listening yet.
		}
		await new Promise((r) => setTimeout(r, 250));
	}
	throw new Error(`the app's WebDriver never answered on ${port}`);
}
