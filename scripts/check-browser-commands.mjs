#!/usr/bin/env node
/**
 * The page runs in the window and in a browser, and a browser gets an answer
 * only to the commands `haruspex-server` or Remote control serves. This check
 * fails on a call to any other command, unless browser-commands.json lists it
 * as one only the window makes.
 *
 *   - Served: what the Rust files in SERVED_BY name.
 *   - Called: `rpc.x(`, `callRpc('x'`, `invoke('x'` and `IPC.x` in src/. An
 *     `invoke` has no browser to answer it even when the command is served.
 *   - Listed: a file with the commands it calls in the window only, or a
 *     folder (ending in `/`) whose code never runs in a browser.
 *
 * It reads text, so it can't see that a listed call is behind
 * `isTauriRuntime()`: check that before you list one.
 *
 * Usage:  node scripts/check-browser-commands.mjs [--list]
 *   --list  print every unserved call, for filling in browser-commands.json
 */
import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const crates = 'src-tauri/crates';

/** Each file that answers a browser, and how it names its commands. */
const SERVED_BY = [
	...['host_rpc', 'skills_rpc', 'project_files'].map((f) => ({
		file: `${crates}/haruspex-services/src/owner/${f}.rs`,
		names: tableNames
	})),
	...['rpc_dispatch', 'rpc_code', 'rpc_jobs', 'rpc_notebooks', 'rpc_shell'].map((f) => ({
		file: `${crates}/haruspex-core/src/http_api/${f}.rs`,
		names: armNames
	})),
	{ file: `${crates}/haruspex-services/src/shell/remote_bridge.rs`, names: armNames },
	...['admin', 'settings_rpc'].map((f) => ({
		file: `${crates}/haruspex-server/src/${f}.rs`,
		names: armNames
	}))
];

/** `("name", HostRpcAccess::…)` rows. */
function tableNames(rust) {
	return [...rust.matchAll(/\("([a-z0-9_]+)",\s*HostRpcAccess::/g)].map((m) => m[1]);
}

/** The strings of `"a" | "b" =>` match arms, wrapped over lines or not. */
export function armNames(rust) {
	const names = [];
	let pending = [];
	for (const raw of rust.split('\n')) {
		const line = raw.trim();
		const arm = line.match(/^(?:\| )?"[a-z0-9_]+"(?: \| "[a-z0-9_]+")*/);
		if (!arm) {
			pending = [];
			continue;
		}
		pending.push(...[...arm[0].matchAll(/"([a-z0-9_]+)"/g)].map((m) => m[1]));
		const rest = line.slice(arm[0].length).trim();
		if (rest.startsWith('=>') || rest.startsWith('if ')) {
			names.push(...pending);
			pending = [];
		} else if (rest !== '' && rest !== '|') {
			pending = [];
		}
	}
	return names;
}

const withoutTests = (rust) => rust.split(/#\[cfg\(test\)\]\s*mod \w+ \{/)[0];
const withoutComments = (ts) => ts.replace(/\/\*[\s\S]*?\*\//g, '').replace(/^\s*\/\/.*$/gm, '');

/** The commands `source` calls: name → whether any call is a raw `invoke`. */
export function calledIn(source) {
	const ts = withoutComments(source);
	const called = new Map();
	const add = (name, raw) => called.set(name, raw || called.get(name) === true);
	for (const m of ts.matchAll(/\brpc\s*\.\s*([a-z][a-z0-9_]*)\b/g)) add(m[1], false);
	for (const m of ts.matchAll(/\bIPC\.([a-z][a-z0-9_]*)\b/g)) add(m[1], false);
	for (const m of ts.matchAll(/\b(callRpc|invoke)\s*(?:<[^(]*>)?\(\s*['"]([a-z][a-z0-9_]*)['"]/g))
		add(m[2], m[1] === 'invoke');
	return called;
}

/** What is wrong: unserved calls nobody listed, and listings no longer true. */
export function problems(calls, served, listed) {
	const unserved = calls
		.filter((c) => c.raw || !served.has(c.command))
		.map((c) => ({ ...c, why: served.has(c.command) ? 'a raw invoke()' : 'not served' }));
	const folders = listed.folders.flatMap((f) => f.paths);
	const files = new Map();
	for (const group of listed.files)
		for (const [file, commands] of Object.entries(group.calls))
			files.set(file, [...(files.get(file) ?? []), ...commands]);
	const found = [];
	for (const c of unserved) {
		if (folders.some((f) => c.file.startsWith(f))) continue;
		if (files.get(c.file)?.includes(c.command)) continue;
		found.push(`${c.file}: ${c.command} (${c.why})`);
	}
	const has = (file, command) => unserved.some((c) => c.file === file && c.command === command);
	for (const [file, commands] of files)
		for (const command of commands)
			if (!has(file, command)) found.push(`browser-commands.json: drop ${command} of ${file}`);
	for (const f of folders)
		if (!unserved.some((c) => c.file.startsWith(f))) found.push(`browser-commands.json: drop ${f}`);
	return { unserved, found };
}

function* walk(dir) {
	for (const entry of readdirSync(dir, { withFileTypes: true })) {
		const path = join(dir, entry.name);
		if (entry.isDirectory()) yield* walk(path);
		else if (/\.(ts|svelte)$/.test(entry.name) && !entry.name.includes('.test.')) yield path;
	}
}

function main() {
	const read = (file) => readFileSync(join(root, file), 'utf8');
	const served = new Set();
	for (const { file, names } of SERVED_BY) {
		const found = names(withoutTests(read(file)));
		if (found.length === 0) {
			console.error(`check-browser-commands: found no commands in ${file}`);
			process.exit(1);
		}
		for (const name of found) served.add(name);
	}
	const registered = new Set(
		[...read('src/lib/ipc/commands.ts').matchAll(/^\t([a-z0-9_]+): '/gm)].map((m) => m[1])
	);
	const calls = [];
	for (const path of walk(join(root, 'src'))) {
		const file = relative(root, path).split(sep).join('/');
		if (/^src\/lib\/(ipc|testing|e2e)\//.test(file)) continue;
		for (const [command, raw] of calledIn(readFileSync(path, 'utf8')))
			if (registered.has(command)) calls.push({ file, command, raw });
	}
	const listed = JSON.parse(read('scripts/browser-commands.json'));
	const { unserved, found } = problems(calls, served, listed);
	if (process.argv.includes('--list')) {
		for (const c of unserved) console.warn(`${c.file}: ${c.command} (${c.why})`);
		return;
	}
	if (found.length > 0) {
		console.error(
			`check-browser-commands: a browser gets no answer to these:\n${found.join('\n')}\n` +
				'Serve the command (owner/host_rpc.rs) and call it through rpc.*, keep the call to the\n' +
				'window with isTauriRuntime(), or list it in scripts/browser-commands.json once it is.'
		);
		process.exit(1);
	}
	console.warn(
		`check-browser-commands: OK, ${calls.length} calls against ${served.size} served commands`
	);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) main();
