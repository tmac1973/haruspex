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

/** An element whose text contains `text`. */
export function byText(text) {
	return $(
		`//*[contains(normalize-space(.), ${JSON.stringify(text)}) and not(*[contains(normalize-space(.), ${JSON.stringify(text)})])]`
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
