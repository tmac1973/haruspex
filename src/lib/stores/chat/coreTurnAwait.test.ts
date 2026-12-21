import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { _resetForTests, debugLogsSince } from '#lib/debugLog.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { readLog } from '../../../../scripts/model-eval/log.mjs';
import { logCoreTurnEvent } from './coreTurnAwait';

beforeEach(() => _resetForTests());
afterEach(() => _resetForTests());

const usage = (session: string, prompt: number): CoreEvent => ({
	type: 'usageUpdate',
	session_id: session,
	prompt_tokens: prompt,
	completion_tokens: 40,
	total_tokens: prompt + 40
});

const step = (session: string, tool: string, status: string): CoreEvent => ({
	type: 'toolStep',
	session_id: session,
	turn_id: 't1',
	step_id: `${tool}-1`,
	tool_name: tool,
	status
});

describe('logCoreTurnEvent', () => {
	it('logs the lines model-eval counts a turn by', () => {
		const calls = { n: 0 };
		for (const e of [
			usage('c1', 5321),
			step('c1', 'load_tools', 'running'),
			step('c1', 'load_tools', 'done'),
			step('c1', 'web_search', 'running'),
			usage('c1', 6100),
			{ type: 'tokenDelta', session_id: 'c1', turn_id: 't1', delta: 'hi', provisional: false }
		] as CoreEvent[]) {
			logCoreTurnEvent(e, 'c1', calls);
		}
		const { lines } = debugLogsSince(0, { limit: 100, contains: '[core] ' });
		expect(lines).toHaveLength(4);
		expect(readLog(lines, 'c1')).toEqual({
			ran: ['load_tools', 'web_search'],
			loads: 1,
			requests: 2,
			promptTokens: [5321, 6100]
		});
		// Another session's turn is not this one's.
		expect(readLog(lines, 'c2').requests).toBe(0);
	});
});
