import test from 'node:test';
import assert from 'node:assert/strict';
import { readLog } from './log.mjs';

const S = '8f1c2a7e-3b4d-4e5f-9a6b-7c8d9e0f1a2b';
const OTHER = '11111111-2222-4333-8444-555555555555';

/**
 * A turn's slice of a dev build's debug log, 2026-12-21: the window's own
 * calls (camera judging, a memory pass) and its retries around the lines
 * `awaitCoreTurn` writes for the turn core runs.
 */
const SAMPLE = [
	'[2026-12-21T12:41:19.001Z] [turn 4] [camera] judging an event waits for the model {"id":812}',
	'[2026-12-21T12:41:19.896Z] [api] non-stream request #2 → http://compute:3000/v1/chat/completions {"model":"nemochonk-nano-derisked","stream":false,"messages":[{"role":"user","chars":1052}],"message_count":1,"total_content_chars":1052,"temperature":0,"max_tokens":200}',
	'[2026-12-21T12:41:21.871Z] [api] non-stream request #2 response {"finish_reason":"length","content_len":0,"has_reasoning":true,"tool_call_count":0,"usage":{"completion_tokens":200,"prompt_tokens":591,"total_tokens":791}}',
	`[2026-12-21T12:41:22.104Z] [turn 4] [core] model call #1 {"session":"${S}","prompt_tokens":5321,"completion_tokens":61}`,
	`[2026-12-21T12:41:22.110Z] [turn 4] [core] tool start: load_tools {"session":"${S}"}`,
	'[2026-12-21T12:41:23.002Z] [turn 4] [camera] alert email not sent {"kind":"paused","why":"off"}',
	`[2026-12-21T12:41:24.517Z] [turn 4] [core] model call #2 {"session":"${S}","prompt_tokens":7408,"completion_tokens":143}`,
	`[2026-12-21T12:41:24.530Z] [turn 4] [core] tool start: generate_image {"session":"${S}"}`,
	`[2026-12-21T12:41:25.000Z] [core] model call #1 {"session":"${OTHER}","prompt_tokens":900,"completion_tokens":12}`,
	`[2026-12-21T12:41:25.100Z] [core] tool start: web_search {"session":"${OTHER}"}`,
	`[2026-12-21T12:41:31.882Z] [turn 4] [core] model call #3 {"session":"${S}","prompt_tokens":8012,"completion_tokens":220}`
].map((line, i) => ({ seq: i + 1, line }));

test("counts the turn's model calls, prompt sizes and tools", () => {
	assert.deepEqual(readLog(SAMPLE, S), {
		ran: ['load_tools', 'generate_image'],
		loads: 1,
		requests: 3,
		promptTokens: [5321, 7408, 8012]
	});
});

test("leaves out the window's own requests", () => {
	const own = SAMPLE.filter(({ line }) => !line.includes('[core] '));
	assert.equal(readLog(own, S).requests, 0);
	assert.deepEqual(readLog(own, S).promptTokens, []);
});

test('counts every session when none is named', () => {
	assert.equal(readLog(SAMPLE).requests, 4);
	assert.equal(readLog(SAMPLE).ran.length, 3);
});
