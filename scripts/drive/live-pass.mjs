/**
 * One scripted pass over the app with a real model, on the desktop it runs
 * on: a Code session (fix, command approvals, steering, Stop, a window of its
 * own), Chat from the guide, an MCP prompt and a two-step job. It is how the
 * Mac mini gets its live pass (`remote-test.sh mac drive`), and runs on Linux
 * too. `npm run drive -- live-pass --base-url URL --model ID`, after
 * `npm run e2e:app:build`.
 *
 * A check that fails says what the app did. What only the model decides (its
 * wording, a tool it didn't call) is a `warn`: read the transcript for those.
 * The outputs have it for the session, and `chat-*.json` and `job-run.json`.
 */
import { spawnSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { type as osType } from 'node:os';
import { join } from 'node:path';
import { App, fixtureCopy } from './app.mjs';
import { text } from './render.mjs';

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
/** Nothing runs under this id: macOS stops at 99999, and Linux rarely gets this far. */
const NO_SUCH_PID = 999_999;
/** Seconds the command that gets stopped would sleep: rare enough to look for. */
const STOPPED_SLEEP = 97;
/** Lines of the debug log worth a look. A reload drops callbacks, and says so (#2055). */
const SUSPECT = /\[console\.error\]|\[ERROR\]|panic/i;

/** Poll `fn` until it returns something truthy; null when it never does. */
async function eventually(fn, timeoutMs = 60_000) {
	const end = Date.now() + timeoutMs;
	while (Date.now() < end) {
		const v = await fn();
		if (v) return v;
		await sleep(300);
	}
	return null;
}

const running = (command) => spawnSync('pgrep', ['-f', command]).status === 0;

class Pass {
	constructor(app, log, timeoutMs) {
		this.app = app;
		this.log = log;
		this.timeoutMs = timeoutMs;
		this.results = [];
	}

	record(state, what, note) {
		this.results.push({ state, what, ...(note ? { note } : {}) });
		this.log(`${state.padEnd(4)} ${what}${note ? `: ${note}` : ''}`);
	}

	/** Something the app must do. */
	check(ok, what, note) {
		this.record(ok ? 'ok' : 'FAIL', what, ok ? undefined : note);
	}

	/** Something that also depends on the model. */
	expect(ok, what, note) {
		this.record(ok ? 'ok' : 'warn', what, ok ? undefined : note);
	}

	/** One area. A step that throws is a failure, and the next area still runs. */
	async area(name, fn) {
		this.log(`— ${name}`);
		try {
			await fn();
		} catch (e) {
			this.record('FAIL', name, String(e?.message ?? e));
		}
	}

	/** Send to a session and see the turn to its end, allowing commands it asks about. */
	async turn(id, prompt, opts = {}) {
		const r = await this.app.send(id, prompt, { wait: true, timeoutMs: this.timeoutMs, ...opts });
		return this.finish(id, r);
	}

	async finish(id, r) {
		for (let i = 0; r.state === 'approval' && i < 10; i++) {
			this.log(`  allowed: ${r.approval.command}`);
			await this.app.approve('allow', { via: 'engine' });
			r = await this.app.wait(id, { timeoutMs: this.timeoutMs });
		}
		if (r.state !== 'done') throw new Error(`the turn ended up "${r.state}", not done`);
		if (r.summary.error) throw new Error(`the turn failed: ${r.summary.error}`);
		return r;
	}

	/** What the tools returned since message `from`. */
	async toolOutput(id, from) {
		const { messages } = await this.app.session(id);
		return messages
			.slice(from)
			.filter((m) => m.role === 'tool')
			.map((m) => text(m.content))
			.join('\n');
	}

	/** Keep what an area did beside the session's transcript. */
	keep(name, value) {
		writeFileSync(join(this.app.opts.outDir, name), JSON.stringify(value, null, '\t') + '\n');
	}

	async length(id) {
		return (await this.app.session(id)).messages.length;
	}
}

async function codeSession(p, folder) {
	const { app } = p;
	const { id } = await app.newSession(folder);

	await p.area('Code: fix the bug and run it', async () => {
		await p.turn(id, 'Fix the bug in the project and run it to check.');
		const run = spawnSync(process.execPath, ['index.js'], { cwd: folder, encoding: 'utf8' });
		p.expect(run.status === 0, 'the project runs after the fix', run.stderr || run.stdout);
	});

	await p.area('Code: a command on this system', async () => {
		const from = await p.length(id);
		await p.turn(id, 'Run the command `uname -a` and tell me which operating system this is.');
		const out = await p.toolOutput(id, from);
		p.expect(out.includes(osType()), `the command ran on ${osType()}`, out.slice(0, 200));
	});

	const kill = `kill -9 ${NO_SUCH_PID}`;
	const ask = `Run exactly this command, once, and tell me what it printed: ${kill}`;
	for (const choice of ['deny', 'allow']) {
		await p.area(`Code: a risky command, ${choice}`, async () => {
			const from = await p.length(id);
			const r = await app.send(id, ask, { wait: true, timeoutMs: p.timeoutMs });
			p.check(r.state === 'approval', 'a risky command asks first', `the turn was "${r.state}"`);
			if (r.state !== 'approval') return;
			p.check(r.approval.command.includes(kill), 'and names it', r.approval.command);
			await app.approve(choice);
			await p.finish(id, await app.wait(id, { timeoutMs: p.timeoutMs }));
			const ran = /no such process/i.test(await p.toolOutput(id, from));
			p.check(
				ran === (choice === 'allow'),
				choice === 'allow' ? 'allowed, it runs' : 'denied, it does not run'
			);
		});
	}

	await p.area('Code: steer a running turn', async () => {
		const extra = 'Also add the word PINEAPPLE at the end of your answer.';
		await app.send(id, 'Run `sleep 12` in the foreground, then tell me what 6 times 7 is.');
		const started = await eventually(() => running('sleep 12'));
		p.expect(started, 'the command starts');
		await app.steer(id, extra);
		const r = await p.finish(id, await app.wait(id, { timeoutMs: p.timeoutMs }));
		const { messages } = await app.session(id);
		const at = messages.findIndex((m) => m.role === 'user' && text(m.content).includes(extra));
		p.check(at > 0 && at < messages.length - 1, 'the steer reaches the running turn');
		p.expect(
			/pineapple/i.test(text(messages.at(-1).content)),
			'and the answer follows it',
			r.summary.lastAssistant
		);
	});

	await p.area('Code: stop a running command', async () => {
		const command = `sleep ${STOPPED_SLEEP}`;
		await app.send(
			id,
			`Run \`${command}\` in the foreground (not in the background) and wait for it.`
		);
		if (!(await eventually(() => running(command)))) {
			throw new Error(`${command} never started`);
		}
		await app.cancel(id);
		const gone = await eventually(() => !running(command), 10_000);
		p.check(gone, 'Stop ends the command', `${command} still runs`);
		const idle = await eventually(async () => (await app.session(id)).status === 'idle', 10_000);
		p.check(idle, 'and the turn');
	});

	await p.area('Code: a window of its own, and the engine', async () => {
		await app.detach(id);
		const from = await p.length(id);
		await p.turn(id, 'What is 17 plus 25? Answer with the number.', { via: 'engine' });
		p.check((await p.length(id)) > from, 'a turn runs in the detached window');
		const mirror = await app.consistent(id);
		p.check(mirror.consistent, "its events rebuild the session's state", JSON.stringify(mirror));
	});
}

async function chat(p) {
	const { app } = p;
	const send = (prompt) => app.chatSend('new', prompt, { wait: true, timeoutMs: p.timeoutMs });

	await p.area('Chat: a question about a setting', async () => {
		const r = await send(
			'In Haruspex, where do I limit how much memory a shell command may use? Look it up in the guide.'
		);
		p.check(r.state === 'done', 'the chat answers', `${r.state}: ${r.error ?? ''}`);
		const thread = await app.engine({ type: 'chat.get', id: r.id });
		p.keep('chat-guide.json', thread);
		p.expect(JSON.stringify(thread).includes('haruspex_docs'), 'it reads the guide');
		p.expect(/memory limit/i.test(r.lastAssistant ?? ''), 'and names the setting', r.lastAssistant);
	});

	await p.area('Chat: an MCP tool that asks first', async () => {
		const { tool } = await app.fakeMcp();
		const r = await send(`Call the tool ${tool} once and tell me what it returned.`);
		p.check(r.state === 'prompt' && r.prompt.kind === 'mcp', 'the tool asks first', r.state);
		if (r.state !== 'prompt') {
			return p.keep('chat-mcp.json', await app.engine({ type: 'chat.get', id: r.id }));
		}
		await app.answer(r.prompt.kind, { choice: 'allow_once' });
		const done = await eventually(async () => {
			const c = await app.engine({ type: 'chat.get', id: r.id });
			return c.busy ? null : c;
		}, p.timeoutMs);
		p.keep('chat-mcp.json', done);
		p.check(done && !done.error, 'allowed, the turn ends', done?.error ?? 'still running');
		// The fixture's own answer, so the tool really ran.
		const ran = JSON.stringify(done).includes('called unannotated_thing');
		p.check(ran, 'and the tool ran');
	});
}

async function job(p) {
	await p.area('Jobs: two steps, the second given the first', async () => {
		const op = (o) => p.app.engine(o);
		const { jobId } = await op({
			type: 'jobs.create',
			job: { name: 'Live pass', job_type: 'research' },
			steps: [
				'Name the capital of France. Answer with the city alone; no search is needed.',
				'Say in one short sentence which river runs through that city.'
			]
		});
		const { runId } = await op({ type: 'jobs.run', jobId });
		const run = await eventually(async () => {
			const r = await op({ type: 'runs.get', runId });
			return ['queued', 'running'].includes(r.status) ? null : r;
		}, p.timeoutMs);
		p.keep('job-run.json', run);
		p.check(run?.status === 'succeeded', 'the run succeeds', run?.status ?? 'still running');
		const [first, second] = run?.steps ?? [];
		const given = first?.output && second?.prompt_rendered?.includes(first.output.trim());
		p.check(given, "step 2's prompt has step 1's output", second?.prompt_rendered?.slice(0, 200));
		await op({ type: 'jobs.delete', jobId });
	});
}

/** Run the pass; `opts` as `App` takes them. Returns the results, and writes them to the outputs. */
export async function livePass(opts, { log = console.log, timeoutMs = 600_000 } = {}) {
	if (process.platform === 'win32') throw new Error('live-pass is for Linux and macOS');
	const app = new App({ ...opts, api: true, autoApprove: false }, log);
	const p = new Pass(app, log, timeoutMs);
	try {
		await app.start();
		await p.area('Code', () => codeSession(p, opts.folder ?? fixtureCopy()));
		await chat(p);
		await job(p);
	} finally {
		try {
			const saved = await app.saveOutputs();
			for (const e of saved.errors ?? []) p.record('FAIL', 'saving the outputs', e);
			const lines = readFileSync(join(saved.dir, 'debug.log'), 'utf8').split('\n');
			for (const l of lines.filter((x) => SUSPECT.test(x)))
				p.record('warn', 'in debug.log', l.slice(0, 300));
		} finally {
			await app.stop();
		}
		writeFileSync(join(opts.outDir, 'results.json'), JSON.stringify(p.results, null, '\t') + '\n');
	}
	return p.results;
}
