#!/usr/bin/env node
/**
 * The release-test skill's haruspex-server pass: a debug server with two
 * users and a real model, on its own data folder and port, checked over
 * HTTPS. Prints one line per check and exits 1 if any failed.
 *
 *   npm run build && (cd src-tauri && cargo build -p haruspex-server)
 *   node .claude/skills/release-test/server-check.mjs --base-url URL --model ID [--port 8790] [--keep]
 *
 * --keep leaves the server running, and prints where, for a browser pass.
 */
import { execFileSync, spawn } from 'node:child_process';
import { randomBytes, randomUUID } from 'node:crypto';
import { existsSync, mkdtempSync, openSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { connect } from 'node:tls';
import { parseArgs } from 'node:util';
import { pinnedFetch } from '../../../scripts/drive/https.mjs';

const { values: opt } = parseArgs({
	options: {
		'base-url': { type: 'string' },
		model: { type: 'string' },
		port: { type: 'string', default: '8790' },
		keep: { type: 'boolean', default: false }
	}
});
if (!opt['base-url'] || !opt.model) {
	console.error('usage: server-check.mjs --base-url URL --model ID [--port N] [--keep]');
	process.exit(2);
}

const ROOT = resolve(import.meta.dirname, '../../..');
const TARGET = join(process.env.CARGO_TARGET_DIR ?? join(ROOT, 'src-tauri/target'), 'debug');
const BIN = join(TARGET, 'haruspex-server');
const BASE = `https://127.0.0.1:${opt.port}`;
for (const [path, how] of [
	[BIN, 'cargo build -p haruspex-server'],
	[join(ROOT, 'build/index.html'), 'npm run build']
])
	if (!existsSync(path)) throw new Error(`${path} is missing: ${how}`);

// A model that is listed may still not load: say so before blaming the server.
const probe = await globalThis.fetch(`${opt['base-url'].replace(/\/$/, '')}/v1/chat/completions`, {
	method: 'POST',
	headers: { 'Content-Type': 'application/json' },
	body: JSON.stringify({
		model: opt.model,
		max_tokens: 5,
		messages: [{ role: 'user', content: 'Say hi' }]
	})
});
if (!probe.ok) {
	console.error(`${opt.model} doesn't answer: ${(await probe.text()).slice(0, 300)}`);
	process.exit(2);
}

const dir = mkdtempSync(join(tmpdir(), 'hx-server-check-'));
const data = join(dir, 'data');
const work = join(dir, 'work');
const log = join(dir, 'server.log');
const passwords = { ann: randomBytes(12).toString('hex'), bob: randomBytes(12).toString('hex') };
const cli = (args, env = {}) =>
	execFileSync(BIN, [...args, '--data-dir', data], {
		encoding: 'utf8',
		stdio: ['ignore', 'pipe', openSync(log, 'a')],
		env: { ...process.env, ...env }
	});

let failed = 0;
async function check(name, run) {
	try {
		await run();
		console.log(`ok    ${name}`);
	} catch (e) {
		failed++;
		console.log(`FAIL  ${name}: ${e.message}`);
	}
}
function equal(got, want, what = 'got') {
	if (got !== want) throw new Error(`${what} ${JSON.stringify(got)}, not ${JSON.stringify(want)}`);
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(what, find, ms) {
	for (const end = Date.now() + ms; Date.now() < end; await sleep(500)) {
		const found = await find();
		if (found) return found;
	}
	throw new Error(`timed out: ${what}`);
}

/** The certificate the server made for itself, as PEM. */
const certificate = () =>
	new Promise((done) => {
		const s = connect({ host: '127.0.0.1', port: Number(opt.port), rejectUnauthorized: false });
		s.on('error', () => done(null));
		s.on('secureConnect', () => {
			const der = s.getPeerCertificate().raw.toString('base64');
			s.destroy();
			done(`-----BEGIN CERTIFICATE-----\n${der}\n-----END CERTIFICATE-----\n`);
		});
	});

let server;
let fetch;
async function start() {
	if (await certificate()) throw new Error(`port ${opt.port} is taken: pass --port`);
	const out = openSync(log, 'a');
	const args = ['--data-dir', data, '--workspaces', work, '--port', opt.port];
	server = spawn(BIN, [...args, '--resources', TARGET, '--web', join(ROOT, 'build')], {
		stdio: ['ignore', out, out]
	});
	fetch = pinnedFetch(await until('the server to answer', certificate, 30_000));
}
async function stop() {
	const gone = new Promise((r) => server.once('exit', r));
	server.kill('SIGTERM');
	await gone;
}

async function login(name, password = passwords[name]) {
	const res = await fetch(`${BASE}/api/v1/auth/login`, {
		method: 'POST',
		headers: { 'Content-Type': 'application/json', 'X-Haruspex': '1', Origin: BASE },
		body: JSON.stringify({ name, password })
	});
	return { status: res.status, cookie: res.headers.get('set-cookie')?.split(';')[0] };
}
async function rpc(cookie, cmd, args = {}) {
	const res = await fetch(`${BASE}/api/v1/rpc/${cmd}`, {
		method: 'POST',
		headers: {
			'Content-Type': 'application/json',
			'X-Haruspex': '1',
			Origin: BASE,
			...(cookie && { Cookie: cookie })
		},
		body: JSON.stringify(args)
	});
	const text = await res.text();
	let json = null;
	try {
		json = JSON.parse(text);
	} catch {
		// Not JSON.
	}
	return { status: res.status, text, json };
}
async function ok(cookie, cmd, args) {
	const r = await rpc(cookie, cmd, args);
	if (r.status !== 200) throw new Error(`${cmd}: HTTP ${r.status}: ${r.text.slice(0, 200)}`);
	return r.json;
}
/** One chat turn as this user, and its answer. */
async function ask(cookie, id, content) {
	const { turnId } = await ok(cookie, 'chat_send_turn', { req: { conversationId: id, content } });
	const running = () => ok(cookie, 'chat_turn_running', { conversationId: id, turnId });
	await until('the turn to end', async () => !(await running()), 180_000);
	const { messages } = await ok(cookie, 'db_get_conversation', { id });
	const last = messages.at(-1);
	if (last?.role !== 'assistant') throw new Error('the turn ended with no answer');
	return last.content;
}

try {
	cli(['add-user', 'ann', '--admin'], { HARUSPEX_PASSWORD: passwords.ann });
	cli(['add-user', 'bob'], { HARUSPEX_PASSWORD: passwords.bob });
	await start();
	let ann, bob;
	const chat = randomUUID();

	await check('both users sign in, and a wrong password is refused', async () => {
		({ cookie: ann } = await login('ann'));
		({ cookie: bob } = await login('bob'));
		if (!ann || !bob) throw new Error('no cookie');
		equal((await login('bob', 'not it')).status, 401);
		equal((await rpc(null, 'db_list_conversations')).status, 401, 'signed out:');
	});
	await check('the web client is served', async () => {
		const res = await fetch(`${BASE}/`);
		equal(res.status, 200);
		if (!(await res.text()).includes('<script')) throw new Error('no page');
	});
	await check('the admin sets the model', () =>
		ok(ann, 'settings_update_section', {
			section: 'inference',
			value: {
				inferenceBackend: {
					mode: 'remote',
					remoteBaseUrl: opt['base-url'],
					remoteModelId: opt.model
				}
			}
		})
	);
	await check('a chat turn is answered and saved', async () => {
		await ok(ann, 'db_create_conversation', { id: chat, title: 'Server check' });
		const answer = await ask(ann, chat, 'Reply with the single word: pineapple');
		if (!/pineapple/i.test(answer)) throw new Error(`answered ${answer.slice(0, 120)}`);
	});
	await check("a user can't see another's chat", async () => {
		equal((await ok(bob, 'db_list_conversations')).length, 0, 'bob lists');
		const r = await rpc(bob, 'db_get_conversation', { id: chat });
		if (r.status === 200) throw new Error("bob read ann's chat");
	});
	await check(
		"a user who isn't an admin can't list users or work outside their folder",
		async () => {
			equal((await ok(ann, 'users_list')).length, 2, 'ann lists');
			equal((await rpc(bob, 'users_list')).status, 403, 'bob lists:');
			const id = randomUUID();
			await ok(bob, 'db_create_conversation', { id, title: 'Outside' });
			const req = { conversationId: id, content: 'hello', workdir: '/etc' };
			const r = await rpc(bob, 'chat_send_turn', { req });
			if (r.status === 200) throw new Error('a turn in /etc was accepted');
		}
	);

	await stop();
	await check('the audit log names who signed in and who was refused', () => {
		const entries = cli(['audit']);
		for (const who of ['ann', 'bob'])
			if (!entries.includes(who)) throw new Error(`no ${who} in it`);
	});
	await check('a backup restores what was there', async () => {
		const file = join(dir, 'backup.tar.gz');
		cli(['backup', file]);
		rmSync(data, { recursive: true });
		cli(['restore', file]);
		await start();
		({ cookie: ann } = await login('ann'));
		const { messages } = await ok(ann, 'db_get_conversation', { id: chat });
		equal(messages.length, 2, 'messages');
	});
	await check('the server log has no panic', () => {
		const bad = readFileSync(log, 'utf8').match(/^.*(panicked at|\bERROR\b).*$/m);
		if (bad) throw new Error(bad[0]);
	});

	if (opt.keep) {
		console.log(`\nleft running: ${BASE} (pid ${server.pid}), data and log in ${dir}`);
		console.log(`sign in as ann / ${passwords.ann} or bob / ${passwords.bob}`);
		server.unref();
	} else await stop();
} finally {
	if (!opt.keep) {
		if (server && server.exitCode === null && server.signalCode === null) server.kill('SIGKILL');
		if (failed) console.log(`\nlog and data: ${dir}`);
		else rmSync(dir, { recursive: true, force: true });
	}
}
process.exit(failed ? 1 : 0);
