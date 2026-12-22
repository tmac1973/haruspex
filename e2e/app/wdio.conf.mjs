/**
 * The built app, driven through WebDriver: tauri-driver in front of
 * WebKitWebDriver (Linux) or msedgedriver (Windows). macOS has no WebDriver
 * for WKWebView, so there the e2e build carries one of its own
 * (tauri-plugin-wdio-webdriver), and each session launches the app and talks
 * to it directly. See docs/testing.md.
 *
 * Build first with `npm run e2e:app:build`; `npm run e2e:app` runs the specs.
 * Each spec file gets a fresh app with the e2e identifier's data wiped, so
 * nothing carries over and the user's own Haruspex data is never touched.
 */
import { spawn, spawnSync } from 'node:child_process';
import { rmSync, mkdirSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { clearTestBuild } from './leftovers.mjs';
import { appBinary, E2E_ID, ROOT, STUB_PIDS } from './paths.mjs';
import { createFakeLlm } from '../fake-llm/server.mjs';

const isWindows = process.platform === 'win32';
const isMac = process.platform === 'darwin';
const PORT = 4444;
/** Screenshots of failed tests; CI uploads it. */
const OUTPUT = join(ROOT, 'e2e', 'app', 'output');

/** The e2e identifier's folders: app data, WebView storage, caches. */
export function e2eDataDirs() {
	if (isWindows) {
		return [process.env.APPDATA, process.env.LOCALAPPDATA]
			.filter(Boolean)
			.map((d) => join(d, E2E_ID));
	}
	if (isMac) {
		const lib = join(homedir(), 'Library');
		return ['Application Support', 'Caches', 'WebKit'].map((d) => join(lib, d, E2E_ID));
	}
	return [
		join(process.env.XDG_DATA_HOME ?? join(homedir(), '.local', 'share'), E2E_ID),
		join(process.env.XDG_CACHE_HOME ?? join(homedir(), '.cache'), E2E_ID),
		join(process.env.XDG_CONFIG_HOME ?? join(homedir(), '.config'), E2E_ID)
	];
}

/** tauri-driver, or on macOS the app itself. */
let driver;
let fakeLlm;

/**
 * The e2e build's own Keychain entries (the service is its identifier;
 * secrets.rs). Every build is signed afresh, and macOS asks before a binary
 * reads an entry another one saved: a prompt nobody answers, and a hung spec.
 */
function forgetKeychainEntries() {
	for (let i = 0; i < 100; i++) {
		const { status } = spawnSync('security', ['delete-generic-password', '-s', E2E_ID], {
			stdio: 'ignore'
		});
		if (status !== 0) return;
	}
}

/** Resolves once the app's own WebDriver answers, or throws after `ms`. */
async function webDriverUp(app, ms = 60_000) {
	const end = Date.now() + ms;
	while (Date.now() < end) {
		if (app.exitCode !== null)
			throw new Error(`the app exited (${app.exitCode}) before its WebDriver started`);
		try {
			const res = await fetch(`http://127.0.0.1:${PORT}/status`);
			if (res.ok) return;
		} catch {
			// Not listening yet.
		}
		await new Promise((r) => setTimeout(r, 250));
	}
	throw new Error(`the app's WebDriver never answered on ${PORT}`);
}

/** Clear a leftover app, and say so: a silent one is how #2058 hid. */
async function clearLeftovers(when, ms) {
	for (const { pid, exe } of await clearTestBuild(ms))
		console.warn(`[e2e] killed a leftover ${exe} (pid ${pid}) ${when}`);
}

export const config = {
	runner: 'local',
	hostname: '127.0.0.1',
	port: PORT,
	specs: ['./specs/*.e2e.mjs'],
	maxInstances: 1,
	capabilities: [
		isMac
			? // The app is already running; the session attaches to its main window.
				{ maxInstances: 1, 'wdio:tauriServiceOptions': { windowLabel: 'main' } }
			: { maxInstances: 1, 'tauri:options': { application: appBinary() } }
	],
	logLevel: 'warn',
	reporters: ['spec'],
	framework: 'mocha',
	mochaOpts: { ui: 'bdd', timeout: 120_000 },
	waitforTimeout: 15_000,
	// A session that can't start costs its spec two minutes, not eight.
	connectionRetryTimeout: 60_000,
	connectionRetryCount: 1,

	onPrepare: async () => {
		fakeLlm = createFakeLlm({ scenario: 'chat-hello' });
		await fakeLlm.listen();
	},
	onComplete: async () => {
		await fakeLlm?.close();
	},

	beforeSession: async () => {
		await clearLeftovers('before the session', 0);
		for (const dir of e2eDataDirs()) rmSync(dir, { recursive: true, force: true });
		if (isMac) forgetKeychainEntries();
		rmSync(STUB_PIDS, { recursive: true, force: true });
		mkdirSync(STUB_PIDS, { recursive: true });
		// Inherited by the app, and by every sidecar it starts.
		const env = { ...process.env, E2E_STUB_PIDS: STUB_PIDS };
		if (isMac) {
			driver = spawn(appBinary(), [], {
				stdio: [null, process.stdout, process.stderr],
				env: { ...env, TAURI_WEBDRIVER_PORT: String(PORT) }
			});
			return webDriverUp(driver);
		}
		const args = [];
		if (isWindows && process.env.MSEDGEDRIVER)
			args.push('--native-driver', process.env.MSEDGEDRIVER);
		driver = spawn(process.env.TAURI_DRIVER ?? 'tauri-driver', args, {
			stdio: [null, process.stdout, process.stderr],
			env
		});
		// `afterSession` never runs for a session that failed to start, and a
		// driver left behind keeps the next spec's from its port.
		process.once('exit', () => driver.kill());
		// tauri-driver listens on 4444 once it is up.
		return new Promise((resolve) => setTimeout(resolve, 1500));
	},
	/** On failure: a screenshot of the app, for the CI artifact. */
	afterTest: async (test, _context, { passed }) => {
		if (passed) return;
		mkdirSync(OUTPUT, { recursive: true });
		const name = `${test.parent} - ${test.title}`.replace(/[^a-z0-9 -]+/gi, '_');
		try {
			await browser.saveScreenshot(join(OUTPUT, `${name}.png`));
		} catch {
			// The app is gone (the sidecar spec kills it); nothing to capture.
		}
	},
	afterSession: async () => {
		driver?.kill();
		await clearLeftovers('after the session', 5_000);
		if (!isMac || !driver) return;
		// Nothing closes the app for us here, and the next spec's app needs the
		// port. Its sidecars outlive it on macOS; the next launch's orphan sweep
		// clears them.
		if (driver.exitCode === null && driver.signalCode === null)
			await new Promise((resolve) => driver.once('exit', resolve));
	}
};
