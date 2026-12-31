#!/usr/bin/env node
/**
 * haruspex-server and App Toolchest together, for real: an admin and two
 * people who share the server, a private App Toolchest in network mode, and a
 * scripted model. Everything is driven through the web client in Chromium.
 *
 *   node scripts/app-toolchest-e2e.mjs [--app-toolchest DIR] [--ports] [--no-build] [--headed] [--keep]
 *
 *   --app-toolchest DIR  a checkout with `pnpm install && pnpm build` done
 *                        (default: ../app-toolchest beside this repository)
 *   --ports              App Toolchest serves each app on a port of this computer's
 *                        network address, instead of under names of their own
 *   --no-build           use the web client and the server built before
 *   --headed             show the browser
 *   --keep               leave the logs, pictures and data behind
 *
 * It runs beside a real install of either: it has a data folder, ports, app
 * names and a home of its own, starts nothing through systemd and removes what
 * it made. Only the image of the `static` template stays, which Podman builds
 * once. Linux, with rootless Podman (`podman.socket`), Caddy, Bubblewrap and
 * git. See docs/testing.md.
 */

import { execFile, spawn } from 'node:child_process';
import { X509Certificate } from 'node:crypto';
import {
	closeSync,
	existsSync,
	mkdirSync,
	mkdtempSync,
	openSync,
	readdirSync,
	readFileSync,
	rmSync,
	statSync,
	writeFileSync
} from 'node:fs';
import { request } from 'node:https';
import { createServer } from 'node:net';
import { networkInterfaces, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { parseArgs, promisify } from 'node:util';
import { chromium } from '@playwright/test';
import { createFakeLlm, MODEL_ID } from '../e2e/fake-llm/server.mjs';

const run = promisify(execFile);
const REPO = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const { values: options } = parseArgs({
	options: {
		'app-toolchest': { type: 'string', default: resolve(REPO, '../app-toolchest') },
		ports: { type: 'boolean', default: false },
		'no-build': { type: 'boolean', default: false },
		headed: { type: 'boolean', default: false },
		keep: { type: 'boolean', default: false },
		help: { type: 'boolean', short: 'h', default: false }
	}
});
if (options.help) {
	const [, about] = /\/\*\*\n([\s\S]*?)\n \*\//.exec(readFileSync(import.meta.filename, 'utf8'));
	console.log(about.replace(/^ \* ?/gm, ''));
	process.exit(0);
}

const TOOLCHEST = join(resolve(options['app-toolchest']), 'packages/manager');
const SERVER = join(REPO, 'src-tauri/target/debug/haruspex-server');
/**
 * A name only this script's programs can look up (`.test` is nobody's, RFC
 * 2606), or with a port for each app this computer's address, which needs none.
 */
const HOST = options.ports
	? Object.values(networkInterfaces())
			.flat()
			.find((a) => a.family === 'IPv4' && !a.internal)?.address
	: 'toolchest.test';
const PASSWORD = 'a-long-enough-password';
const TAG = process.pid.toString(36);
const APP = `e2e-${TAG}`;
const APP_2 = `e2e-${TAG}-two`;

const dir = mkdtempSync(join(tmpdir(), 'haruspex-toolchest-'));
const logs = join(dir, 'logs');
mkdirSync(logs);
/** What to undo, the last first. */
const undo = [];

// ---- Small helpers ----

const began = Date.now();
const step = (what) => console.log(`[${((Date.now() - began) / 1000).toFixed(0)}s] ${what}`);

function check(ok, what) {
	if (!ok) throw new Error(`Not so: ${what}`);
	console.log(`  ok  ${what}`);
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** Try `fn` until it gives something. */
async function until(what, fn, ms = 60_000) {
	const end = Date.now() + ms;
	let last;
	while (Date.now() < end) {
		try {
			const got = await fn();
			if (got) return got;
		} catch (e) {
			last = e;
		}
		await sleep(250);
	}
	throw new Error(`Waited ${ms / 1000}s for ${what}${last ? `: ${last.message}` : ''}`);
}

const taken = new Set();
async function freePort() {
	for (;;) {
		const port = await new Promise((done, failed) => {
			const s = createServer();
			s.once('error', failed);
			s.listen(0, '127.0.0.1', () => {
				const { port } = s.address();
				s.close(() => done(port));
			});
		});
		if (!taken.has(port)) {
			taken.add(port);
			return port;
		}
	}
}

/** Start a program whose output goes to a log; resolves to a way to stop it. */
function start(name, command, args, env) {
	const log = openSync(join(logs, `${name}.log`), 'a');
	// A group of its own, so that what it started ends with it.
	const child = spawn(command, args, { env, detached: true, stdio: ['ignore', log, log] });
	closeSync(log);
	const over = new Promise((done) => {
		child.once('exit', done);
		child.once('error', done);
	});
	const signal = (which) => {
		try {
			process.kill(-child.pid, which);
		} catch {
			// It ended.
		}
	};
	const stop = async () => {
		if (child.pid && child.exitCode === null && child.signalCode === null) {
			signal('SIGTERM');
			await Promise.race([over, sleep(15_000).then(() => signal('SIGKILL'))]);
			await over;
		}
	};
	undo.push(stop);
	return { stop };
}

const logged = (name) => readFileSync(join(logs, `${name}.log`), 'utf8');

function filesIn(folder) {
	return readdirSync(folder, { recursive: true })
		.map((f) => join(folder, f))
		.filter((f) => statSync(f, { throwIfNoEntry: false })?.isFile());
}

// ---- Before anything starts ----

async function preflight() {
	if (process.platform !== 'linux') throw new Error('This needs Linux.');
	if (!HOST) throw new Error('--ports needs a network address.');
	for (const [tool, arg] of [
		['podman', '--version'],
		['caddy', 'version'],
		['bwrap', '--version'],
		['git', '--version']
	]) {
		await run(tool, [arg]).catch(() => {
			throw new Error(`${tool} is missing.`);
		});
	}
	if (!existsSync(join(TOOLCHEST, 'dist/index.js'))) {
		throw new Error(
			`No built App Toolchest in ${options['app-toolchest']}. Clone it, run "pnpm install && pnpm build" there, or say where it is with --app-toolchest.`
		);
	}
	for (const app of [APP, APP_2]) {
		const there = await run('podman', ['container', 'exists', `tc-app-${app}`]).then(
			() => true,
			() => false
		);
		if (there) throw new Error(`There is a container tc-app-${app} already.`);
	}
	if (options['no-build']) return;
	step('Building the web client and haruspex-server');
	const big = { cwd: REPO, maxBuffer: 1 << 28 };
	await Promise.all([
		run('npm', ['run', 'build'], big),
		run('cargo', ['build', '--manifest-path', 'src-tauri/Cargo.toml', '-p', 'haruspex-server'], big)
	]);
}

// ---- App Toolchest ----

async function startToolchest() {
	const data = join(dir, 'toolchest');
	const caddyAdmin = await freePort();
	const httpsPort = await freePort();
	const first = 20_000 + (process.pid % 100) * 100;
	const file = join(dir, 'toolchest.toml');
	writeFileSync(
		file,
		[
			`dataDir = "${data}"`,
			`listen = "127.0.0.1:${await freePort()}"`,
			`networkHost = "${HOST}"`,
			`caddyPort = ${await freePort()}`,
			`httpsPort = ${httpsPort}`,
			`caddyAdmin = "http://127.0.0.1:${caddyAdmin}"`,
			`portRange = "${first}-${first + 99}"`,
			...(options.ports
				? ['appAddresses = "port"', `appPortRange = "${first + 10_000}-${first + 10_099}"`]
				: []),
			''
		].join('\n')
	);
	// No TC_* of a real install may reach it.
	const env = Object.fromEntries(
		Object.entries(process.env).filter(([k]) => !k.startsWith('TC_') && k !== 'NODE_OPTIONS')
	);
	env.TC_CONFIG = file;

	const from = (path) => import(pathToFileURL(join(TOOLCHEST, 'dist', path)).href);
	const { loadConfig } = await from('config.js');
	const { renderHostCaddyfile } = await from('routing/caddyfile.js');
	const config = loadConfig({ env, configFile: file });
	mkdirSync(data, { recursive: true });
	const caddyfile = join(dir, 'Caddyfile');
	writeFileSync(caddyfile, renderHostCaddyfile(config, { persist: false }));

	const { createRuntime } = await from('runtime/index.js');
	const { ensureImage, TemplateRegistry } = await from('templates/registry.js');
	const runtime = createRuntime(config);
	undo.push(async () => {
		for (const app of [APP, APP_2]) await run('podman', ['rm', '-f', '--ignore', `tc-app-${app}`]);
	});
	await ensureImage(runtime, new TemplateRegistry().get('static'));
	await runtime.close();

	start('caddy', 'caddy', ['run', '--config', caddyfile, '--adapter', 'caddyfile'], {
		...env,
		XDG_CONFIG_HOME: join(data, 'caddy/config'),
		XDG_DATA_HOME: join(data, 'caddy/data')
	});
	const caFile = join(data, 'caddy/data/caddy/pki/authorities/local/root.crt');
	await until("Caddy's certificate", () => existsSync(caFile));
	const manager = () =>
		start('toolchest', process.execPath, [join(TOOLCHEST, 'dist/index.js')], env);
	const toolchest = {
		url: `https://${HOST}:${httpsPort}`,
		httpsPort,
		ca: readFileSync(caFile, 'utf8'),
		running: manager(),
		/** Read `url` as a device that trusts the certificate. */
		get: (url) => get(url, readFileSync(caFile, 'utf8')),
		async restart() {
			this.running = manager();
			await this.up();
		},
		up: () =>
			until('App Toolchest', async () => (await toolchest.get(`${toolchest.url}/api/info`)).ok)
	};
	await toolchest.up();
	return toolchest;
}

function get(url, ca) {
	return new Promise((done, failed) => {
		const req = request(
			url,
			// Without one: the server's own certificate, on this computer.
			{
				ca,
				rejectUnauthorized: !!ca,
				lookup: (_n, o, cb) =>
					o.all ? cb(null, [{ address: '127.0.0.1', family: 4 }]) : cb(null, '127.0.0.1', 4)
			},
			(res) => {
				let text = '';
				res.on('data', (d) => (text += d));
				res.on('end', () => done({ ok: res.statusCode === 200, status: res.statusCode, text }));
			}
		);
		req.on('error', failed);
		req.setTimeout(10_000, () => req.destroy(new Error('no answer')));
		req.end();
	});
}

// ---- haruspex-server ----

/** Only for the server and what it starts: the name leads to this computer. */
function withHost(args) {
	const hosts = join(dir, 'hosts');
	const names = join(dir, 'nsswitch.conf');
	writeFileSync(hosts, `127.0.0.1 localhost ${HOST}\n::1 localhost\n`);
	writeFileSync(names, 'passwd: files\ngroup: files\nhosts: files dns\n');
	// prettier-ignore
	return ['--die-with-parent', '--dev-bind', '/', '/', '--ro-bind', hosts, '/etc/hosts',
		'--ro-bind', names, '/etc/nsswitch.conf', '--', SERVER, ...args];
}

async function startHaruspex() {
	const home = join(dir, 'home');
	const data = join(dir, 'haruspex');
	const work = join(dir, 'work');
	for (const d of [home, data, work]) mkdirSync(d);
	const env = {
		PATH: process.env.PATH,
		LANG: 'C.UTF-8',
		HOME: home,
		XDG_RUNTIME_DIR: home,
		RUST_LOG: 'info,haruspex=debug'
	};
	const base = ['--config', '/dev/null', '--data-dir', data];
	const secret = join(dir, 'password');
	writeFileSync(secret, PASSWORD, { mode: 0o600 });
	const cli = (...args) => run(SERVER, [...args, ...base], { env });
	for (const [name, ...more] of [['ann', '--admin'], ['bob'], ['eve']]) {
		await cli('add-user', name, ...more, '--password-file', secret);
	}
	const port = await freePort();
	const url = `https://127.0.0.1:${port}`;
	const serve = async () => {
		const running = start(
			'haruspex',
			'bwrap',
			withHost([
				...base,
				'--workspaces',
				work,
				'--web',
				join(REPO, 'build'),
				'--port',
				String(port)
			]),
			env
		);
		await until('haruspex-server', async () => (await get(url)).ok);
		return running;
	};
	return { url, data, work, cli, serve, running: await serve() };
}

// ---- The browser ----

async function launch() {
	const browser = await chromium.launch({
		headless: !options.headed,
		args: options.ports
			? []
			: [`--host-resolver-rules=MAP ${HOST} 127.0.0.1, MAP *.${HOST} 127.0.0.1`]
	});
	undo.push(() => browser.close());
	return browser;
}

/** All the model was sent. */
const told = [];

/** Everyone's pages, for the pictures of a failure. */
const people = [];

/** `name`, signed in to haruspex-server in a browser of their own. */
async function person(browser, haruspex, name) {
	const context = await browser.newContext({
		ignoreHTTPSErrors: true,
		viewport: { width: 1280, height: 900 }
	});
	const page = await context.newPage();
	page.setDefaultTimeout(15_000);
	const who = {
		name,
		page,
		context,
		/** Call the server as the page does; a refusal is `{ error }`. */
		call: (cmd, args = {}) =>
			page.evaluate(
				async ([cmd, args]) => {
					const res = await fetch(`/api/v1/rpc/${cmd}`, {
						method: 'POST',
						headers: { 'Content-Type': 'application/json', 'X-Haruspex': '1' },
						body: JSON.stringify(args)
					});
					const text = await res.text();
					const body = text ? JSON.parse(text) : null;
					return res.ok ? { value: body } : { error: body?.error ?? String(res.status) };
				},
				[cmd, args]
			),
		async get(cmd, args) {
			const { value, error } = await who.call(cmd, args);
			if (error) throw new Error(`${name}: ${cmd}: ${error}`);
			return value;
		},
		async signIn() {
			await page.goto(haruspex.url);
			await page.getByPlaceholder('Name').fill(name);
			await page.getByPlaceholder('Password').fill(PASSWORD);
			await page.getByRole('button', { name: 'Sign in', exact: true }).click();
			await page.getByRole('tab', { name: 'Code' }).waitFor();
		},
		async code() {
			await page.goto(haruspex.url);
			await page.getByRole('tab', { name: 'Code' }).click();
		},
		async settings(category) {
			await page.goto(haruspex.url);
			await page.getByRole('button', { name: 'Settings', exact: true }).click();
			await page
				.getByRole('navigation', { name: 'Settings categories' })
				.getByRole('button', { name: category, exact: true })
				.click();
		},
		/** Say something in the open session, and wait for the answer. */
		async say(message, answer) {
			await page.getByRole('textbox', { name: 'Message' }).fill(message);
			await page.keyboard.press('Enter');
			await page
				.getByTestId('code-transcript')
				.getByText(answer)
				.last()
				.waitFor({ timeout: 120_000 });
		}
	};
	people.push(who);
	await who.signIn();
	return who;
}

// ---- The run ----

async function main() {
	await preflight();
	step('Starting a private App Toolchest, haruspex-server and model');
	const scenarios = join(dir, 'scenarios');
	mkdirSync(scenarios);
	const model = createFakeLlm({ dir: scenarios });
	const llm = `http://127.0.0.1:${await model.listen(0)}`;
	undo.push(() => model.close());
	const [toolchest, haruspex, browser] = await Promise.all([
		startToolchest(),
		startHaruspex(),
		launch()
	]);

	step('Ann, the admin, connects App Toolchest by its fingerprint');
	const ann = await person(browser, haruspex, 'ann');
	await ann.get('settings_update_section', {
		section: 'inference',
		payload: {
			inferenceBackend: {
				mode: 'remote',
				remoteBaseUrl: llm,
				remoteServers: [
					{
						url: llm,
						name: '',
						apiKeyId: null,
						hidden: false,
						models: {
							[MODEL_ID]: {
								contextSize: 32768,
								contextSource: 'manual',
								vision: false,
								visionSource: 'manual',
								updatedAt: 0
							}
						}
					}
				],
				remoteModelId: MODEL_ID,
				remoteBackendKind: 'generic'
			}
		}
	});
	await setUpToolchest(ann, toolchest);
	await connect(ann, toolchest);
	const saved = await ann.get('settings_get_section', { section: 'integrations' });
	const { servers } = saved.value.integrations.mcp;
	const serverId = servers.find((x) => x.source.entryId === 'app-toolchest').id;
	const tool = (name) => `mcp__${serverId}__${name}`;
	/** What the model says: `[what the last message matches, words or a tool call]`. */
	const plays = async (...turns) => {
		const list = turns.map(([match, reply]) => ({
			match,
			reply: typeof reply === 'string' ? { content: reply } : { tool_calls: [reply] }
		}));
		const title = { match: { lastUser: '^Title this' }, reply: { content: 'A title' } };
		writeFileSync(join(scenarios, 'now.json'), JSON.stringify([title, ...list]));
		told.push(...model.requests.map((r) => JSON.stringify(r)));
		const res = await fetch(`${llm}/__scenario`, {
			method: 'POST',
			body: JSON.stringify({ name: 'now' })
		});
		if (!res.ok) throw new Error(await res.text());
	};
	const writesAndPushes = (words, done) =>
		plays(
			[
				{ lastUser: 'say hello' },
				{ name: 'fs_write_text', arguments: { path: 'public/hello.txt', content: `${words}\n` } }
			],
			[{ toolResult: 'hello\\.txt' }, { name: 'deploy_push', arguments: { message: 'Say hello' } }],
			[{ toolResult: '.' }, done]
		);

	step('Bob gets the permission in a page that is open already');
	const bob = await person(browser, haruspex, 'bob');
	const eve = await person(browser, haruspex, 'eve');
	const refused = async (who, what, cmd, args, because) => {
		const { error } = await who.call(cmd, args);
		check(error && because.test(error), `${who.name} can't ${what} (${error ?? 'it worked'})`);
	};
	for (const [cmd, args] of [
		['deploy_apps', {}],
		['deploy_templates', {}],
		[
			'deploy_provision_start',
			{ id: 'x', app: APP, template: 'static', folder: join(haruspex.work, 'bob'), name: 'x' }
		]
	]) {
		await refused(bob, `call ${cmd} before that`, cmd, args, /permission|may not|admin/i);
	}
	await bob.code();
	await bob.page.getByRole('button', { name: 'New session' }).first().click();
	const dialog = bob.page.getByRole('dialog');
	await dialog.getByText('New project', { exact: true }).click();
	await chooseProjectsFolder(bob);
	check((await dialog.getByText('Deploy to').count()) === 0, 'Bob is not offered Deploy to');
	await mayDeploy(ann, 'bob');
	await dialog.getByText('Deploy to').waitFor();
	check(true, 'and is, as soon as Ann ticks May deploy');

	step('Bob makes an app, and an agent without a shell changes and pushes it');
	await newProject(bob, APP);
	const bobsSession = await openSession(bob);
	await writesAndPushes('hello from bob', 'Bob, it is on the preview.');
	await bob.say('say hello', 'Bob, it is on the preview.');
	// The addresses haruspex was told, which are what its people open.
	const made = await bob.get('deploy_target_get', { sessionId: bobsSession });
	const origin = (name) =>
		options.ports
			? new RegExp(`^https://${HOST}:\\d+/?$`)
			: new RegExp(`^https://${name}\\.${HOST}:${toolchest.httpsPort}/?$`);
	check(origin(APP).test(made.liveUrl), `the live site is at ${made.liveUrl}`);
	check(origin(`${APP}-preview`).test(made.previewUrl), `the preview is at ${made.previewUrl}`);
	const at = (kind) => new URL('/hello.txt', kind === 'live' ? made.liveUrl : made.previewUrl).href;
	const shows = (app, kind, words) =>
		until(`"${words}" on the ${kind} site of ${app}`, async () =>
			(await toolchest.get(at(kind))).text.includes(words)
		);
	await shows(APP, 'preview', 'hello from bob');
	check(true, 'the preview has what the agent wrote');

	step('Bob publishes it');
	await publish(bob);
	await shows(APP, 'live', 'hello from bob');
	check(true, 'and so does the live site');

	step('Ann lowers the limit to the one app he has');
	await setLimit(ann, 1);
	const another = { id: 'more', app: APP_2, template: 'static', name: APP_2 };
	const folder = join(haruspex.work, 'bob');
	const over = await bob.call('deploy_provision_start', { ...another, folder });
	const said = over.error ?? over.value.error;
	check(/each person may have one/.test(said), `Bob can't make another (${said})`);
	await setLimit(ann, 5);

	step('Eve, who may deploy too, tries every way into it');
	await mayDeploy(ann, 'eve');
	const target = await bob.get('deploy_target_get', { sessionId: bobsSession });
	const stolen = gitAccess(haruspex, target.id);
	check(stolen.password.length > 20, 'haruspex keeps a git token for it');
	const NOT_HERS = /administrator/;
	const published = (await bob.get('deploy_state', { sessionId: bobsSession })).preview.id;
	check((await eve.get('deploy_apps')).apps.length === 0, 'Eve sees none of the apps');
	for (const [cmd, more] of [
		['deploy_state', {}],
		['deploy_target_get', {}],
		['deploy_changes', {}],
		['deploy_push', { message: 'x' }],
		['deploy_publish', { id: 'eve-1', commit: published }],
		['deploy_reconnect', {}],
		['deploy_target_forget', {}]
	]) {
		const { error, value } = await eve.call(cmd, { sessionId: bobsSession, ...more });
		check(
			error || value === null,
			`Eve gets nothing from ${cmd} on Bob's session (${error ?? value})`
		);
	}
	await refused(eve, 'read every app', 'deployed_apps', {}, NOT_HERS);
	await refused(eve, 'take one', 'deployed_app_give', { appId: 'x', to: null }, NOT_HERS);
	await refused(
		eve,
		'allow herself more',
		'user_set_deploy',
		{ id: 'x', mayDeploy: true },
		NOT_HERS
	);
	const evesWork = join(haruspex.work, 'eve');
	for (const [what, open] of [
		["open Bob's app", true],
		['make one with its name', false]
	]) {
		const answer = await eve.call('deploy_provision_start', {
			id: `eve-${open}`,
			app: APP,
			template: 'static',
			folder: evesWork,
			name: `stolen-${open}`,
			open
		});
		const why = answer.error ?? answer.value.error;
		check(why && answer.value?.outcome !== 'done', `Eve can't ${what} (${why})`);
	}
	await newProject(eve, null, 'mine');
	const evesSession = await openSession(eve);
	for (const [name, args] of [
		['app_status', {}],
		['app_logs', {}],
		['app_promote', {}],
		['app_rollback', { release_id: 1 }],
		['preview_screenshot', {}],
		['app_exec', { command: 'cat /etc/passwd' }],
		['app_connect', {}]
	]) {
		await plays(
			[{ lastUser: `try ${name}` }, { name: tool(name), arguments: { app: APP, ...args } }],
			[{ toolResult: '.' }, `Tried ${name}.`]
		);
		await eve.say(`try ${name}`, `Tried ${name}.`);
		const answer = model.requests
			.flatMap((r) => r.messages)
			.findLast((m) => m.role === 'tool')?.content;
		const text = JSON.stringify(answer);
		check(
			/no app called|is not permitted in this session/.test(text) && !text.includes('syncedCommit'),
			`her agent's ${name}: ${text.slice(0, 160)}`
		);
	}
	const asks = await lsRemote(toolchest, target.gitUrl);
	check(/Username|Authentication/i.test(asks ?? ''), 'git without the token is turned away');
	const reads = async (access) =>
		(await lsRemote(toolchest, withUser(target.gitUrl, access))) === null;
	check(await reads(stolen), "Bob's token works until his app is taken");

	step("Ann gives Bob's app to Eve");
	await give(ann, APP, 'eve');
	const gone = await bob.call('deploy_push', { sessionId: bobsSession, message: 'x' });
	check(
		gone.error || gone.value?.error,
		`Bob is refused at once (${gone.error ?? JSON.stringify(gone.value)})`
	);
	check(!(await bob.get('deploy_apps')).apps.includes(APP), 'the app is no longer his');
	await until("the end of Bob's git token", async () => !(await reads(stolen)));
	check(true, 'his git token ends');
	check(!existsSync(credential(haruspex, target.id)), 'and haruspex forgets it');
	await openApp(eve, APP);
	const evesApp = await openSession(eve);
	check(evesApp !== evesSession, 'Eve opens it as a project');
	await writesAndPushes('hello from eve', 'Eve, it is on the preview.');
	await eve.say('say hello', 'Eve, it is on the preview.');
	await shows(APP, 'preview', 'hello from eve');
	await publish(eve);
	await shows(APP, 'live', 'hello from eve');
	check(true, 'and pushes and publishes it');

	step('Bob loses the permission while App Toolchest is off');
	await bob.code();
	await bob.page.getByRole('button', { name: 'New session' }).first().click();
	await newProject(bob, APP_2);
	const second = await bob.get('deploy_target_get', { sessionId: await openSession(bob) });
	const secret = gitAccess(haruspex, second.id);
	await toolchest.running.stop();
	await ann.settings('Users');
	await box(ann, 'bob').click();
	await ann.page.getByRole('button', { name: 'Stop', exact: true }).click();
	await until('the box', async () => !(await box(ann, 'bob').isChecked()));
	await refused(bob, 'use App Toolchest any more', 'deploy_apps', {}, /permission|may not|admin/i);
	await ann.settings('Code');
	await ann.page.getByText('Replacing its git token…').waitFor();
	await ann.page.getByText('Check that App Toolchest is running.').waitFor();
	check(true, 'the list says what is still to do');
	await haruspex.running.stop();
	haruspex.running = await haruspex.serve();
	await toolchest.restart();
	const works = async () => (await lsRemote(toolchest, withUser(second.gitUrl, secret))) === null;
	check(await works(), 'the old token still works when App Toolchest is back');
	await until('the clean-up after a restart', async () => !(await works()), 120_000);
	check(true, 'and ends by itself, after a restart of haruspex-server');

	step('Ann removes Eve and her data');
	await ann.settings('Users');
	await ann.page.getByRole('button', { name: 'Remove' }).last().click();
	await ann.page.getByText('Delete their data too').click();
	await ann.page
		.getByRole('dialog')
		.getByText(/stays? online/)
		.waitFor();
	await ann.page.getByRole('button', { name: 'Remove and delete' }).click();
	await ann.page.getByText('Removed eve and deleted their data.').waitFor({ timeout: 60_000 });
	await shows(APP, 'live', 'hello from eve');
	check(true, 'her site is still up');
	const all = await ann.get('deployed_apps');
	check(all.apps.length === 2 && all.apps.every((a) => !a.owner), 'both apps belong to the admins');

	step('Looking for git tokens where they must not be');
	await haruspex.running.stop();
	const secrets = [stolen, secret].map((a) => decodeURIComponent(a.password));
	const found = [haruspex.work, logs, haruspex.data]
		.flatMap(filesIn)
		.filter((f) => secrets.some((t) => readFileSync(f).includes(t)));
	check(found.length === 0, `no log, project or database has one (${found.join(', ') || 'none'})`);
	check(
		!secrets.some((t) => [...told, JSON.stringify(model.requests)].join('').includes(t)),
		'and the model never saw one'
	);
}

/** Where haruspex keeps the git access of target `id`. */
function credential(haruspex, id) {
	return (
		filesIn(haruspex.data).find((f) => f.endsWith(`/app-toolchest/git/${id}`)) ?? '/nonexistent'
	);
}

/** Ask for the app's branches with plain git; null when it answers, else what git said. */
async function lsRemote(toolchest, url) {
	const here = `${HOST}:${toolchest.httpsPort}:127.0.0.1`;
	// prettier-ignore
	const args = ['-c', 'http.sslVerify=false', '-c', 'credential.helper=',
		'-c', `http.curloptResolve=${here}`, 'ls-remote', url];
	const env = { PATH: process.env.PATH, HOME: join(dir, 'home'), GIT_TERMINAL_PROMPT: '0' };
	return run('git', args, { env }).then(
		() => null,
		(e) => e.stderr
	);
}

/** The user and token in it. Git writes the port's colon as `%3a`. */
function gitAccess(haruspex, id) {
	const line = readFileSync(credential(haruspex, id), 'utf8').trim();
	const { username, password } = new URL(line.replace(/%3a(\d+)$/i, ':$1'));
	return { username, password };
}

/** `gitUrl` with that user and token. */
function withUser(gitUrl, access) {
	return Object.assign(new URL(gitUrl), access).href;
}

/** The May deploy box of `name` in Settings → Users, which is open. */
function box(ann, name) {
	return ann.page
		.locator('li')
		.filter({ hasText: name })
		.getByRole('checkbox', { name: 'May deploy' });
}

async function mayDeploy(ann, name) {
	await ann.settings('Users');
	await box(ann, name).click();
	await until(`${name}'s permission`, async () =>
		(await ann.get('users_list')).some((u) => u.name === name && u.mayDeploy)
	);
}

/** The first new project asks for it: their own folder, where the picker starts. */
async function chooseProjectsFolder({ page }) {
	await page.getByRole('button', { name: 'Choose projects folder…' }).click();
	await page.getByRole('dialog').getByRole('button', { name: 'Choose this folder' }).click();
	await page.getByRole('textbox', { name: 'Project name' }).waitFor();
}

/** In New session: a project called `name`, with `app` for it unless that is null. */
async function newProject(who, app, name = app) {
	const { page } = who;
	const dialog = page.getByRole('dialog');
	if (!(await dialog.isVisible())) {
		await who.code();
		await page.getByRole('button', { name: 'New session' }).first().click();
	}
	await dialog.getByText('New project', { exact: true }).click();
	const field = dialog.getByRole('textbox', { name: 'Project name' });
	const choose = dialog.getByRole('button', { name: 'Choose projects folder…' });
	await field.or(choose).waitFor();
	if (await choose.isVisible()) await chooseProjectsFolder(who);
	await field.fill(name);
	await dialog.getByText(app ? 'App Toolchest' : 'Nowhere', { exact: true }).click();
	if (app) await dialog.getByRole('textbox', { name: 'App name' }).fill(app);
	await dialog.getByRole('button', { name: 'Start session' }).click();
	await dialog.waitFor({ state: 'hidden', timeout: 120_000 });
}

async function openApp(who, app) {
	const { page } = who;
	await who.code();
	await page.getByRole('button', { name: 'New session' }).first().click();
	const dialog = page.getByRole('dialog');
	await dialog.getByText('New project', { exact: true }).click();
	await dialog.getByText('Open your app', { exact: true }).click();
	await dialog.getByRole('combobox', { name: 'App' }).selectOption(app);
	await dialog.getByRole('button', { name: 'Start session' }).click();
	await dialog.waitFor({ state: 'hidden', timeout: 120_000 });
}

/** The id of the session that was opened last. */
async function openSession(who) {
	await who.page.getByRole('textbox', { name: 'Message' }).waitFor();
	const all = await who.get('code_session_list');
	return all.toSorted((a, b) => b.updatedAt - a.updatedAt)[0].id;
}

async function publish(who) {
	const { page } = who;
	const button = page.getByTestId('deploy-publish');
	await until('Publish', () => button.isEnabled());
	await button.click();
	const dialog = page.getByRole('dialog');
	await dialog.getByRole('button', { name: 'Publish', exact: true }).click();
	await dialog.getByText(/It's live at/).waitFor({ timeout: 120_000 });
	await dialog.getByRole('button', { name: 'Close' }).last().click();
}

async function setLimit(ann, most) {
	await ann.settings('Code');
	const field = ann.page.getByLabel('Apps per person');
	await field.fill(String(most));
	await field.press('Enter');
	await until('the limit', async () => {
		const { value } = await ann.get('settings_get_section', { section: 'code' });
		return JSON.stringify(value).includes(`"deployMaxAppsPerUser":${most}`);
	});
}

async function give(ann, app, to) {
	await ann.settings('Code');
	const row = ann.page.locator('li').filter({ hasText: app });
	await row.getByRole('button', { name: 'Give to…' }).click();
	await ann.page.getByLabel('Give to').selectOption({ label: to });
	await ann.page.getByRole('button', { name: 'Give', exact: true }).click();
	await row.getByText(to, { exact: true }).waitFor();
}

async function setUpToolchest(ann, toolchest) {
	const page = await ann.context.newPage();
	await page.goto(`${toolchest.url}/setup`);
	await page.getByLabel('Username').fill('owner');
	await page.locator('input[name=password]').fill(PASSWORD);
	await page.getByLabel('Confirm password').fill(PASSWORD);
	await page.getByRole('button', { name: 'Create account' }).click();
	await page.waitForURL((u) => u.pathname !== '/setup');
	await page.close();
}

async function connect(ann, toolchest) {
	await ann.settings('Code');
	const section = ann.page.locator('#app-toolchest');
	await section.getByLabel('App Toolchest address').fill(`${HOST}:${toolchest.httpsPort}`);
	await section.getByRole('button', { name: 'Find' }).click();
	const trust = section.getByRole('button', { name: 'Trust and connect' });
	await trust.waitFor();
	const fingerprint = new X509Certificate(toolchest.ca).fingerprint256;
	check(
		(await section.innerText()).includes(fingerprint),
		"the fingerprint shown is the server's own"
	);
	await trust.click();
	const opens = ann.context.waitForEvent('page');
	await section.getByRole('button', { name: 'Sign in' }).click();
	const tab = await opens;
	await tab.getByRole('button', { name: 'Approve' }).click();
	const paste = section.getByLabel('Address of the page');
	await until(
		'the sign-in',
		async () => (await section.innerText()).includes('Connected') || (await paste.isVisible())
	);
	if (!(await section.innerText()).includes('Connected')) {
		await paste.fill(tab.url());
		await section.getByRole('button', { name: 'Finish' }).click();
	}
	await section.getByText('Connected', { exact: true }).waitFor();
	await until(
		'the list without an error',
		async () => (await section.getByRole('alert').count()) === 0
	);
	await tab.close();
}

// ---- Start, report, clean up ----

let failed = null;
const stopped = (signal) => {
	failed ??= new Error(`Stopped by ${signal}`);
	void end();
};
process.once('SIGINT', () => stopped('SIGINT'));
process.once('SIGTERM', () => stopped('SIGTERM'));

let ending = null;
function end() {
	ending ??= (async () => {
		if (failed) {
			for (const { name, page } of people) {
				await page.screenshot({ path: join(logs, `${name}.png`) }).catch(() => {});
			}
			const kept = join(REPO, 'e2e/toolchest-output');
			rmSync(kept, { recursive: true, force: true });
			await run('cp', ['-r', logs, kept]).catch(() => {});
			console.error(`\nFAILED: ${failed.stack ?? failed}\nLogs and pictures: ${kept}`);
		}
		for (const back of undo.reverse()) {
			await Promise.resolve(back()).catch((e) => console.error(`Cleaning up: ${e.message}`));
		}
		if (options.keep) console.log(`Kept: ${dir}`);
		// Containers write as users that only Podman's namespace may delete.
		else await run('podman', ['unshare', 'rm', '-rf', dir]).catch((e) => console.error(e.message));
		process.exit(failed ? 1 : 0);
	})();
	return ending;
}

try {
	await main();
	step('All of it works');
} catch (e) {
	failed ??= e;
}
await end();
