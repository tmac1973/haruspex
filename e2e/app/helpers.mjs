/** Steps shared by the real-app specs. Uses WebdriverIO's global `browser`. */
import { existsSync, readFileSync } from 'node:fs';
import { DEFAULT_PORT } from '../fake-llm/server.mjs';
import { seedSavedItems } from './storage.mjs';

export const FAKE_LLM = `http://127.0.0.1:${DEFAULT_PORT}`;

/**
 * Remote mode at the fake LLM: no local server, no first-run wizard. Tools
 * are all sent, as the scenarios call them by name without loading them.
 */
export const REMOTE = {
	dismissedStartupNotice: true,
	deferTools: 'off',
	inferenceBackend: {
		mode: 'remote',
		remoteBaseUrl: FAKE_LLM,
		remoteServers: [
			{
				url: FAKE_LLM,
				name: '',
				apiKeyId: null,
				hidden: false,
				models: {
					'fake-model': {
						contextSize: 32768,
						contextSource: 'manual',
						vision: false,
						visionSource: 'manual',
						updatedAt: 0
					}
				}
			}
		],
		remoteModelId: 'fake-model',
		remoteBackendKind: 'generic'
	}
};

/** Local mode, as a fresh install has it, without the startup notice. */
export const LOCAL = { dismissedStartupNotice: true };

export async function useScenario(name) {
	const r = await fetch(`${FAKE_LLM}/__scenario`, {
		method: 'POST',
		body: JSON.stringify({ name })
	});
	if (!r.ok) throw new Error(`fake LLM refused scenario ${name}: ${await r.text()}`);
}

/**
 * Write the settings the app reads at load, then start it over at the root.
 * A first launch sends a fresh install to /setup, and the layout starts no
 * server while it is there, so this always lands on /.
 */
export async function seed(settings) {
	await browser.waitUntil(
		async () => (await browser.execute(() => document.readyState)) === 'complete',
		{ timeout: 30_000, timeoutMsg: 'the app window never finished loading' }
	);
	await seedSavedItems(browser, { 'haruspex-settings': JSON.stringify(settings) });
}

/** Send a chat message from the composer. */
export async function sendChat(text) {
	const input = await $('textarea[placeholder^="Type a message"]');
	await input.waitForEnabled({ timeout: 30_000 });
	await input.setValue(text);
	await browser.keys('Enter');
}

/** Every chat request the fake LLM has had since its scenario was loaded. */
export async function llmRequests() {
	return (await fetch(`${FAKE_LLM}/__requests`)).json();
}

/** A string as an XPath literal, quotes and all. */
function xpathLiteral(s) {
	if (!s.includes("'")) return `'${s}'`;
	if (!s.includes('"')) return `"${s}"`;
	return `concat('${s.replaceAll("'", `', "'", '`)}')`;
}

/**
 * The XPath test for an accessible name: the aria-label, the title, or the
 * text. `match` is 'exact', 'prefix' or 'contains'.
 */
function nameTest(name, match) {
	const n = xpathLiteral(name);
	const test = (v) =>
		match === 'exact'
			? `normalize-space(${v})=${n}`
			: match === 'prefix'
				? `starts-with(normalize-space(${v}), ${n})`
				: `contains(normalize-space(${v}), ${n})`;
	return `(${test('@aria-label')} or ${test('@title')} or ${test('.')})`;
}

/**
 * Elements with `role` (a button, or anything with that role attribute) named
 * `name`, as Playwright's getByRole finds them. Hidden ones included: pick a
 * displayed one with `shown`.
 */
export function byRole(role, name, match = 'exact') {
	const tag = role === 'button' ? `(self::button or @role='button')` : `@role='${role}'`;
	return $$(`//*[${tag} and ${nameTest(name, match)}]`);
}

/**
 * On macOS the e2e build's own WebDriver (tauri-plugin-wdio-webdriver) acts
 * through synthetic DOM events, not the real pointer. Two things differ:
 * clicking an <option> doesn't select it, and nothing ever matches :hover.
 */
const syntheticEvents = process.platform === 'darwin';

/**
 * Picks the option of `select` whose text is `text`, and fires its change.
 * `b` is the browser, for a caller outside WebdriverIO's runner.
 */
export async function choose(select, text, b = browser) {
	if (!syntheticEvents) return select.selectByVisibleText(text);
	const found = await b.execute(
		(el, want) => {
			const option = [...el.options].find((o) => o.text.trim() === want);
			if (!option) return false;
			el.value = option.value;
			el.dispatchEvent(new Event('input', { bubbles: true }));
			el.dispatchEvent(new Event('change', { bubbles: true }));
			return true;
		},
		select,
		text
	);
	if (!found) throw new Error(`no option "${text}" in the select`);
}

/**
 * Moves the pointer over `el`. On macOS, where :hover never matches, it also
 * shows what a real hover would: the controls `reveal` (a CSS selector)
 * matches, through a stylesheet rule, so a re-render keeps them shown.
 */
export async function hover(el, reveal) {
	await el.moveTo();
	if (!syntheticEvents || !reveal) return;
	await browser.execute((selector) => {
		const style = document.createElement('style');
		style.textContent = `${selector} { opacity: 1 !important; transition: none !important; }`;
		document.head.append(style);
	}, reveal);
}

/**
 * The first displayed element `find` (a function returning a `$$` query)
 * finds, waiting for one. A function, so each try queries the page again.
 */
export async function shown(find, timeout = 15_000) {
	let found;
	await browser.waitUntil(
		async () => {
			for (const el of await find()) {
				if (await el.isDisplayed()) {
					found = el;
					return true;
				}
			}
			return false;
		},
		{ timeout, timeoutMsg: 'no such element was displayed' }
	);
	return found;
}

/** A displayed element with `role` and `name`. */
export function role(role, name, match = 'exact', timeout = 15_000) {
	return shown(() => byRole(role, name, match), timeout);
}

/**
 * From now on, keep a log of the IPC calls the page makes, and answer the
 * commands in `stubs` with their value instead of running them (a print
 * window, a send). `__TAURI_INTERNALS__.invoke` can't be replaced, but each
 * call goes out as a `fetch` to the IPC protocol (`ipc://localhost/<cmd>`,
 * `http://ipc.localhost/<cmd>` on Windows), so that is where this listens. A
 * reload drops it.
 */
export async function spyIpc(stubs = {}) {
	await browser.execute((stubs) => {
		window.__ipcCalls = [];
		window.__realFetch ??= window.fetch;
		const realFetch = window.__realFetch;
		window.fetch = (input, init) => {
			const url = typeof input === 'string' ? input : (input?.url ?? '');
			const hit = /^(?:ipc:\/\/localhost|https?:\/\/ipc\.localhost)\/([^?#]+)/.exec(url);
			if (!hit) return realFetch(input, init);
			const cmd = decodeURIComponent(hit[1]);
			let args = null;
			try {
				args = typeof init?.body === 'string' ? JSON.parse(init.body) : null;
			} catch {
				// A binary body: the command name is enough.
			}
			window.__ipcCalls.push({ cmd, args });
			if (!Object.hasOwn(stubs, cmd)) return realFetch(input, init);
			return Promise.resolve(
				new Response(JSON.stringify(stubs[cmd] ?? null), {
					headers: { 'Tauri-Response': 'ok', 'Content-Type': 'application/json' }
				})
			);
		};
	}, stubs);
}

/** The arguments of each call to `cmd` since `spyIpc`. */
export function ipcCalls(cmd) {
	return browser.execute(
		(cmd) => (window.__ipcCalls ?? []).filter((c) => c.cmd === cmd).map((c) => c.args),
		cmd
	);
}

/** An element whose text contains `text`. */
export function byText(text) {
	return $(
		`//*[contains(normalize-space(.), ${JSON.stringify(text)}) and not(*[contains(normalize-space(.), ${JSON.stringify(text)})])]`
	);
}

/** The first displayed element whose text contains `text`, waiting for one. */
export function textShown(text, timeout = 15_000) {
	const t = xpathLiteral(text);
	return shown(
		() =>
			$$(`//*[contains(normalize-space(.), ${t}) and not(*[contains(normalize-space(.), ${t})])]`),
		timeout
	);
}

/** The pid a stub sidecar recorded, or null if it has not (yet, or fully) written one. */
export function stubPid(dir, name) {
	const file = `${dir}/${name}.pid`;
	if (!existsSync(file)) return null;
	const pid = Number(readFileSync(file, 'utf8'));
	return Number.isInteger(pid) && pid > 0 ? pid : null;
}

/** Is a process alive? (Signal 0 tests without signalling, on Windows too.) */
export function alive(pid) {
	try {
		process.kill(pid, 0);
		return true;
	} catch {
		return false;
	}
}

/**
 * The pid of the test build that spawned `child`: its parent, checked against
 * the build's executable path so the user's own Haruspex can never be the one
 * killed. Searching by path alone is not enough — the previous spec's app can
 * still be exiting, and killing that one leaves this spec's app, and its
 * sidecar, running.
 */
export async function appPid(binary, child) {
	const { readFileSync, readlinkSync } = await import('node:fs');
	const { execFileSync } = await import('node:child_process');
	if (process.platform === 'win32') {
		const ps = (cmd) =>
			execFileSync('powershell', ['-NoProfile', '-Command', cmd], { encoding: 'utf8' }).trim();
		const parent = ps(
			`(Get-CimInstance Win32_Process -Filter "ProcessId=${Number(child)}").ParentProcessId`
		);
		if (!parent) return null;
		const path = ps(`(Get-Process -Id ${Number(parent)}).Path`);
		return path.toLowerCase() === binary.toLowerCase() ? Number(parent) : null;
	}
	if (process.platform === 'darwin') {
		const ps = (field, pid) =>
			execFileSync('ps', ['-o', `${field}=`, '-p', String(Number(pid))], {
				encoding: 'utf8'
			}).trim();
		try {
			const parent = Number(ps('ppid', child));
			// comm is the path the app was launched by, which wdio.conf.mjs gives in full.
			return ps('comm', parent) === binary ? parent : null;
		} catch {
			return null;
		}
	}
	try {
		// The fields after the parenthesised command name: state, then ppid.
		const stat = readFileSync(`/proc/${child}/stat`, 'utf8');
		const parent = Number(stat.slice(stat.lastIndexOf(')') + 2).split(' ')[1]);
		return readlinkSync(`/proc/${parent}/exe`) === binary ? parent : null;
	} catch {
		// The child is gone, or its parent is not ours to read.
		return null;
	}
}
