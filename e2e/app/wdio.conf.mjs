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
import { spawn } from 'node:child_process';
import { rmSync, mkdirSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { delimiter, join } from 'node:path';
import { clearTestBuild, killTestBuild } from './leftovers.mjs';
import {
	forgetKeychainEntries,
	isMac,
	MAC_CAPABILITIES,
	webDriverEnv,
	webDriverUp
} from './macos.mjs';
import { appBinary, E2E_ID, FAKE_BIN, OPENED_LINKS, ROOT, STUB_PIDS } from './paths.mjs';
import { createFakeLlm } from '../fake-llm/server.mjs';

const isWindows = process.platform === 'win32';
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
		return [
			...['Application Support', 'Caches', 'WebKit'].map((d) => join(lib, d, E2E_ID)),
			// Where WebKit really keeps it for a binary outside a bundle: under the
			// binary's name. A dev build shares it, and loses only a cache: what it
			// saves is in its own data folder (src/lib/persist.ts).
			join(lib, 'WebKit', 'haruspex')
		];
	}
	return [
		join(process.env.XDG_DATA_HOME ?? join(homedir(), '.local', 'share'), E2E_ID),
		join(process.env.XDG_CACHE_HOME ?? join(homedir(), '.cache'), E2E_ID),
		join(process.env.XDG_CONFIG_HOME ?? join(homedir(), '.config'), E2E_ID)
	];
}

/**
 * A folder for the front of the app's PATH, whose `xdg-open` notes the address
 * in OPENED_LINKS rather than open the browser of whoever runs the tests.
 * Linux only: elsewhere the app opens links with the system's own program.
 */
function fakeXdgOpen() {
	rmSync(OPENED_LINKS, { force: true });
	mkdirSync(FAKE_BIN, { recursive: true });
	const script = `#!/bin/sh\nprintf '%s\\n' "$1" >> '${OPENED_LINKS}'\n`;
	writeFileSync(join(FAKE_BIN, 'xdg-open'), script, { mode: 0o755 });
	return FAKE_BIN;
}

/** tauri-driver, or on macOS the app itself. */
let driver;
let fakeLlm;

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
			? { maxInstances: 1, ...MAC_CAPABILITIES }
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
				env: { ...env, ...webDriverEnv(PORT) }
			});
			return webDriverUp(driver, PORT);
		}
		if (!isWindows) env.PATH = fakeXdgOpen() + delimiter + env.PATH;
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
		if (!isMac) return clearLeftovers('after the session', 5_000);
		if (!driver) return;
		// Nothing closes the app for us here, and the next spec's app needs the
		// port. Its sidecars outlive it on macOS, so they go after it.
		if (driver.exitCode === null && driver.signalCode === null)
			await new Promise((resolve) => driver.once('exit', resolve));
		killTestBuild();
	}
};
