/**
 * Turns over the unified server on 8788, as another computer's device runs
 * them: a chat turn stopped while the model is still answering, a long
 * conversation compacted, a Code session that reads a file and is stopped
 * mid-turn, and a research job run to the end. The real app, the fake model
 * (`e2e/fake-llm/scenarios/api-turns.json`), and nothing but HTTPS.
 */
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { execFileSync } from 'node:child_process';
import { REMOTE, seed, useScenario } from '../helpers.mjs';
import { eventually, startApi } from '../api.mjs';

/** @type {import('../api.mjs').Api} */
let api;

before(async () => {
	await useScenario('api-turns');
	await seed(REMOTE);
	api = await startApi();
});

/** Whether a turn's `turnComplete` (or `turnError`) for `session` has been seen. */
const ended = (session) => (seen) =>
	seen.some(
		(e) => ['turnComplete', 'turnError'].includes(e.event?.type) && e.event.session_id === session
	);

describe('chat', () => {
	it('stops a turn while the model is still answering', async () => {
		const id = `api-cancel-${Date.now()}`;
		const stream = api.events(ended(id), { ms: 45_000 });
		await new Promise((r) => setTimeout(r, 500));
		const ack = await api.ok('chat_send_turn', {
			req: { conversationId: id, content: 'take your time with this one' }
		});
		await eventually(
			async () =>
				(await api.ok('chat_turn_running', { conversationId: id, turnId: ack.turnId })) === true,
			{ what: 'the turn starting' }
		);
		expect(await api.ok('chat_cancel_turn', { conversationId: id })).toBe(true);
		// It ends well before the model's 30 s.
		const seen = await stream;
		expect(ended(id)(seen)).toBe(true);
		expect(await api.ok('chat_turn_running', { conversationId: id, turnId: ack.turnId })).toBe(
			false
		);
		const saved = await api.ok('db_get_conversation', { id });
		expect(JSON.stringify(saved.messages)).not.toContain('should never arrive');
	});

	it('compacts a long conversation into a summary', async () => {
		const id = `api-compact-${Date.now()}`;
		await api.ok('db_create_conversation', { id, title: 'Beetles' });
		const said = [
			['user', 'first beetle question: what is a stag beetle?'],
			['assistant', 'A stag beetle is a large beetle with big mandibles.'],
			['user', 'second: where do they live?'],
			['assistant', 'In old woodland across Europe.'],
			['user', 'third: what do they eat?'],
			['assistant', 'Adults drink tree sap; larvae eat rotting wood.'],
			['user', 'fourth: are they rare?'],
			['assistant', 'They are protected in several countries.'],
			['user', 'fifth: do they fly?'],
			['assistant', 'Yes, on warm summer evenings.'],
			['user', 'sixth: how long do they live?'],
			['assistant', 'Several years as larvae, a few weeks as adults.']
		];
		for (const [role, content] of said) {
			await api.ok('db_save_message', { conversationId: id, role, content });
		}
		const summary = await api.ok('chat_compact', { conversationId: id });
		expect(summary).toContain('Earlier we talked about stag beetles');
		const after = await api.ok('db_get_conversation', { id });
		expect(after.messages[0].role).toBe('system');
		expect(after.messages[0].content).toContain('Earlier we talked about stag beetles');
		expect(after.messages.length).toBeLessThan(said.length + 1);
		// The latest turns are kept as they were.
		expect(after.messages.at(-1).content).toBe('Several years as larvae, a few weeks as adults.');
	});
});

describe('a Code session', () => {
	let root;

	before(() => {
		root = mkdtempSync(join(tmpdir(), 'haruspex-e2e-code-'));
		writeFileSync(join(root, 'README.md'), '# Hello from the e2e repo\n');
		execFileSync('git', ['init', '-q'], { cwd: root });
	});

	after(() => rmSync(root, { recursive: true, force: true }));

	it('reads a file in its folder, is stopped mid-turn, and is deleted', async () => {
		const session = await api.ok('code_session_create', { root });
		expect(session.id).toBeTruthy();
		expect((await api.ok('code_session_list')).some((s) => s.id === session.id)).toBe(true);

		// The session's window saves its thread; a client reads the turn's
		// outcome, as the window does.
		const outcome = async (turnId) =>
			eventually(
				async () => {
					const o = await api.ok('code_turn_outcome', { sessionId: session.id });
					return o?.turnId === turnId && o.finished && o;
				},
				{ ms: 45_000, what: `Code turn ${turnId} finishing` }
			);

		const first = await api.ok('code_send_turn', {
			req: { sessionId: session.id, repoRoot: root, content: 'what does the readme say?' }
		});
		const read = await outcome(first.turnId);
		expect(read.error ?? null).toBeNull();
		const said = JSON.stringify(read.added);
		expect(said).toContain('fs_read_text');
		expect(said).toContain('The README says hello from the e2e repo.');

		const slow = await api.ok('code_send_turn', {
			req: { sessionId: session.id, repoRoot: root, content: 'think it over slowly' }
		});
		await new Promise((r) => setTimeout(r, 1000));
		await api.ok('code_cancel_turn', { sessionId: session.id });
		const stopped = await outcome(slow.turnId);
		expect(stopped.error).toBeTruthy();
		expect(JSON.stringify(stopped.added)).not.toContain('should never arrive');

		await api.ok('code_session_delete', { id: session.id });
		expect((await api.ok('code_session_list')).some((s) => s.id === session.id)).toBe(false);
	});

	it('refuses a folder outside a project', async () => {
		const r = await api.rpc('code_send_turn', {
			req: { sessionId: 'nope', repoRoot: '/', content: 'hello' }
		});
		expect(r.status).toBe(403);
	});
});

describe('a job', () => {
	it('is made, runs both steps in core, and each step sees the one before', async () => {
		const name = `API weather ${Date.now()}`;
		const jobId = await api.ok('db_create_job', {
			input: {
				name,
				description: null,
				working_dir: '',
				auto_approve_tools: false,
				job_type: 'research',
				schedule_kind: 'manual',
				schedule_config: null
			}
		});
		await api.ok('db_replace_job_steps', {
			jobId,
			steps: [
				{ prompt: 'Find the weather in Lisbon.', deep_research: false },
				{ prompt: 'Summarise it in one line.', deep_research: false }
			]
		});
		const runId = await api.ok('jobs_run_now', { jobId });
		const run = await eventually(
			async () => {
				const r = await api.ok('db_get_job_run', { runId });
				return ['succeeded', 'failed', 'cancelled'].includes(r.status) && r;
			},
			{ ms: 60_000, what: 'the job run ending' }
		);
		expect(run.status).toBe('succeeded');
		expect(run.steps.map((s) => [s.status, s.output])).toEqual([
			['succeeded', 'Lisbon today: sunny, 21 °C, light wind.'],
			['succeeded', 'In short: sunny and mild.']
		]);
		expect((await api.ok('db_list_job_runs', { jobId })).some((r) => r.id === runId)).toBe(true);
		await api.ok('db_delete_job', { id: jobId });
	});
});
