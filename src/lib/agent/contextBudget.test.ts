import { describe, it, expect, beforeEach } from 'vitest';
import {
	estimateTokens,
	estimateMessagesTokens,
	trimOldToolMessages,
	fitMessagesToBudget,
	describeContextManaged,
	recordTokenCalibration,
	getTokenCalibration,
	resetTokenCalibration,
	parseContextOverflow,
	DROPPED_TURNS_NOTE,
	OVERSIZED_MESSAGE_MAX_TOKENS
} from './contextBudget';
import type { ChatMessage } from '#lib/api.ts';
import { RecallArchive } from '#lib/agent/recallArchive.ts';

// Calibration is module-global; keep tests isolated.
beforeEach(() => resetTokenCalibration());

const sys = (content: string): ChatMessage => ({ role: 'system', content });
const user = (content: string): ChatMessage => ({ role: 'user', content });
const asst = (content: string): ChatMessage => ({ role: 'assistant', content });
const tool = (content: string, id = 't'): ChatMessage => ({
	role: 'tool',
	content,
	tool_call_id: id
});

describe('estimateTokens', () => {
	it('is zero for empty strings', () => {
		expect(estimateTokens('')).toBe(0);
	});

	it('is monotonic in length', () => {
		expect(estimateTokens('x'.repeat(100))).toBeLessThan(estimateTokens('x'.repeat(1000)));
	});

	it('roughly tracks bytes / 3.5', () => {
		expect(estimateTokens('x'.repeat(350))).toBe(100);
	});
});

describe('estimateMessagesTokens', () => {
	it('sums message estimates plus per-message overhead', () => {
		const msgs = [user('a'.repeat(350)), asst('b'.repeat(350))];
		// 100 + 100 content tokens, plus a small per-message overhead.
		expect(estimateMessagesTokens(msgs)).toBeGreaterThan(200);
		expect(estimateMessagesTokens(msgs)).toBeLessThan(220);
	});

	it('counts tool schemas when provided', () => {
		const msgs = [user('hi')];
		const tools = [
			{
				type: 'function' as const,
				function: { name: 'f', description: 'd'.repeat(350), parameters: {} }
			}
		];
		expect(estimateMessagesTokens(msgs, tools)).toBeGreaterThan(estimateMessagesTokens(msgs));
	});

	it('counts image_url parts and reasoning_details instead of treating them as zero tokens', () => {
		const textOnly = estimateMessagesTokens([user('describe this')]);
		const withImages = estimateMessagesTokens([
			{
				role: 'user',
				content: [
					{ type: 'text', text: 'describe this' },
					{ type: 'image_url', image_url: { url: 'data:image/png;base64,abc' } },
					{ type: 'image_url', image_url: { url: 'data:image/png;base64,def' } }
				]
			}
		]);
		expect(withImages - textOnly).toBe(2048);

		const plainAssistant = estimateMessagesTokens([asst('done')]);
		const withReasoningDetails = estimateMessagesTokens([
			{
				role: 'assistant',
				content: 'done',
				reasoning_details: [{ type: 'reasoning.encrypted', data: 'x'.repeat(700) }]
			}
		]);
		expect(withReasoningDetails).toBeGreaterThan(plainAssistant + 100);
	});
});

describe('trimOldToolMessages', () => {
	it('stubs all but the most recent few tool messages', () => {
		const msgs = [tool('a'), tool('b'), tool('c'), tool('d'), tool('e')];
		const trimmed = trimOldToolMessages(msgs);
		expect(trimmed).toBe(true);
		// First two stubbed, last three preserved.
		expect(typeof msgs[0].content === 'string' && (msgs[0].content as string)).toContain(
			'[Trimmed:'
		);
		expect(typeof msgs[1].content === 'string' && (msgs[1].content as string)).toContain(
			'[Trimmed:'
		);
		expect(msgs[2].content).toBe('c');
		expect(msgs[4].content).toBe('e');
	});

	it('is a no-op when there are few tool messages', () => {
		const msgs = [tool('a'), tool('b')];
		expect(trimOldToolMessages(msgs)).toBe(false);
	});
});

/**
 * Trimming to a budget instead of to the floor.
 *
 * The all-but-three sweep is a cliff: the moment a long agentic turn crosses
 * the line it loses every tool result it is working from. A coding run that
 * had read twenty source files was left holding three, reported the code as
 * missing from disk, and spent the rest of its budget rediscovering that. It
 * happened five times in one 12-hour run.
 */
describe('trimOldToolMessages — budgeted', () => {
	/** A tool result of a known, controllable size. */
	const sized = (chars: number, id: string) => tool('x'.repeat(chars), id);

	it('stops as soon as the messages fit, rather than stubbing everything', () => {
		const msgs = [
			sized(3500, 'a'), // ~1000 tokens each
			sized(3500, 'b'),
			sized(3500, 'c'),
			sized(3500, 'd'),
			sized(3500, 'e'),
			sized(3500, 'f')
		];
		const before = estimateMessagesTokens(msgs);
		// Ask for a cut of roughly one message's worth.
		expect(trimOldToolMessages(msgs, { budget: before - 900 })).toBe(true);

		const stubbed = msgs.filter((m) => String(m.content).startsWith('[Trimmed:'));
		expect(stubbed).toHaveLength(1);
		expect(estimateMessagesTokens(msgs)).toBeLessThanOrEqual(before - 900);
	});

	it('spends the expensive results first', () => {
		// Age decides eligibility; size decides order. A 60-token list_dir
		// result costs nothing to keep — the 40k file read is the problem.
		const msgs = [sized(100, 'small'), sized(35000, 'huge'), sized(100, 'small2')];
		msgs.push(tool('recent1', 'r1'), tool('recent2', 'r2'), tool('recent3', 'r3'));
		const before = estimateMessagesTokens(msgs);
		trimOldToolMessages(msgs, { budget: before - 1000 });

		expect(String(msgs[1].content)).toContain('[Trimmed:');
		expect(msgs[0].content).toBe('x'.repeat(100));
		expect(msgs[2].content).toBe('x'.repeat(100));
	});

	it('never touches the most recent results, however large', () => {
		const msgs = [sized(100, 'old'), sized(35000, 'r1'), sized(35000, 'r2'), sized(35000, 'r3')];
		// A budget it cannot possibly reach without eating the recent three.
		trimOldToolMessages(msgs, { budget: 1 });
		expect(String(msgs[1].content)).not.toContain('[Trimmed:');
		expect(String(msgs[2].content)).not.toContain('[Trimmed:');
		expect(String(msgs[3].content)).not.toContain('[Trimmed:');
	});

	it('does nothing at all when already under budget', () => {
		const msgs = [sized(3500, 'a'), sized(3500, 'b'), tool('c'), tool('d'), tool('e')];
		const snapshot = JSON.stringify(msgs);
		expect(trimOldToolMessages(msgs, { budget: 1_000_000 })).toBe(false);
		expect(JSON.stringify(msgs)).toBe(snapshot);
	});

	it('counts the tool schemas against the budget when given them', () => {
		const msgs = [sized(3500, 'a'), sized(3500, 'b'), tool('c'), tool('d'), tool('e')];
		const tools = [
			{
				type: 'function' as const,
				function: { name: 'f', description: 'd'.repeat(35000), parameters: {} }
			}
		];
		// Under budget on messages alone; over once the schemas are counted.
		const msgsOnly = estimateMessagesTokens(msgs);
		expect(trimOldToolMessages(msgs, { budget: msgsOnly + 100 })).toBe(false);
		expect(trimOldToolMessages(msgs, { budget: msgsOnly + 100, tools })).toBe(true);
	});

	it('leaves an already-stubbed result alone instead of re-stubbing it', () => {
		const msgs = [sized(3500, 'a'), sized(3500, 'b'), tool('c'), tool('d'), tool('e')];
		trimOldToolMessages(msgs, { budget: 1 });
		const after = JSON.stringify(msgs);
		// A second pass has nothing eligible left, so it must report no change
		// rather than wrapping a stub in another stub.
		expect(trimOldToolMessages(msgs, { budget: 1 })).toBe(false);
		expect(JSON.stringify(msgs)).toBe(after);
	});
});

/**
 * "4000 chars dropped" is not actionable. The model has to be able to tell an
 * evicted read from a file that is not there — that confusion is what turned
 * trimming into five unbuilt phases.
 */
describe('the trim stub names the call it replaced', () => {
	it('names the tool and its path', () => {
		const msgs: ChatMessage[] = [
			{
				role: 'assistant',
				content: '',
				tool_calls: [
					{
						id: 'c1',
						type: 'function',
						function: {
							name: 'fs_read_text',
							arguments: JSON.stringify({ path: 'crates/core/src/lib.rs' })
						}
					}
				]
			},
			tool('x'.repeat(4000), 'c1'),
			tool('a'),
			tool('b'),
			tool('c')
		];
		trimOldToolMessages(msgs);
		const stub = String(msgs[1].content);
		expect(stub).toContain('fs_read_text(crates/core/src/lib.rs)');
		expect(stub).toContain('DROPPED TO SAVE SPACE');
		expect(stub).toContain('says nothing about what it contained');
	});

	it('falls back to a generic phrase when the call cannot be found', () => {
		const msgs = [tool('x'.repeat(4000), 'orphan'), tool('a'), tool('b'), tool('c')];
		trimOldToolMessages(msgs);
		expect(String(msgs[0].content)).toContain('an earlier tool call');
	});

	it('uses the name alone when the arguments will not parse', () => {
		const msgs: ChatMessage[] = [
			{
				role: 'assistant',
				content: '',
				tool_calls: [
					{ id: 'c1', type: 'function', function: { name: 'code_grep', arguments: '{oops' } }
				]
			},
			tool('x'.repeat(4000), 'c1'),
			tool('a'),
			tool('b'),
			tool('c')
		];
		trimOldToolMessages(msgs);
		expect(String(msgs[1].content)).toContain('code_grep is no longer in scope');
	});
});

describe('fitMessagesToBudget', () => {
	const fits = (msgs: ChatMessage[], contextSize: number, reserveOutput: number) =>
		estimateMessagesTokens(msgs) <= contextSize - reserveOutput;

	it('returns null and does not mutate when already under budget', () => {
		const msgs = [sys('prompt'), user('hello')];
		const snapshot = JSON.stringify(msgs);
		const info = fitMessagesToBudget(msgs, 32768, { reserveOutput: 8192 });
		expect(info).toBeNull();
		expect(JSON.stringify(msgs)).toBe(snapshot);
	});

	it('returns null when context size is unknown (0)', () => {
		const msgs = [user('x'.repeat(1_000_000))];
		expect(fitMessagesToBudget(msgs, 0, { reserveOutput: 8192 })).toBeNull();
	});

	it('trims old tool messages to fit', () => {
		const msgs = [
			sys('p'),
			user('q'),
			tool('x'.repeat(40_000)),
			tool('y'.repeat(40_000)),
			tool('recent 1'),
			tool('recent 2'),
			tool('recent 3')
		];
		const info = fitMessagesToBudget(msgs, 32768, { reserveOutput: 8192 });
		expect(info).not.toBeNull();
		expect(info!.trimmedTools).toBe(true);
		expect(info!.truncatedMessages).toBe(0);
		expect(fits(msgs, 32768, 8192)).toBe(true);
	});

	it('truncates a single oversized message', () => {
		const msgs = [sys('p'), user('x'.repeat(500_000))];
		const info = fitMessagesToBudget(msgs, 32768, { reserveOutput: 8192 });
		expect(info).not.toBeNull();
		expect(info!.truncatedMessages + info!.droppedTurns).toBeGreaterThan(0);
		expect(fits(msgs, 32768, 8192)).toBe(true);
	});

	it('cuts one huge newest result without stubbing the small earlier ones', () => {
		// The shape of a turn where one Python print dumped a whole API
		// catalogue: stubbing every earlier result could not have made it fit.
		const msgs = [
			sys('p'),
			user('q'),
			tool('search result one '.repeat(200), 'a'),
			tool('search result two '.repeat(200), 'b'),
			tool('python', 'c'),
			tool('python', 'd'),
			tool('{"mod":1}\n'.repeat(100_000), 'e')
		];
		const info = fitMessagesToBudget(msgs, 262144, { reserveOutput: 8192 });
		expect(info).not.toBeNull();
		expect(info!.truncatedMessages).toBe(1);
		expect(info!.trimmedTools).toBe(false);
		expect(String(msgs[2].content)).toContain('search result one');
		expect(String(msgs[3].content)).toContain('search result two');
		expect(fits(msgs, 262144, 8192)).toBe(true);
	});

	it('keeps at most a fixed size of one huge message on a large window', () => {
		// A large MCP result on a 256K window: a quarter of the budget would
		// keep ~60k tokens of it.
		const msgs = [sys('p'), user('q'), tool('{"row":1}\n'.repeat(200_000), 'mcp')];
		const info = fitMessagesToBudget(msgs, 262144, { reserveOutput: 8192 });
		expect(info!.truncatedMessages).toBe(1);
		const kept = estimateTokens(String(msgs[2].content));
		expect(kept).toBeLessThanOrEqual(OVERSIZED_MESSAGE_MAX_TOKENS + 100);
		expect(kept).toBeGreaterThan(OVERSIZED_MESSAGE_MAX_TOKENS / 2);
		expect(String(msgs[2].content)).toContain('Call the tool again for a narrower part');
		expect(String(msgs[2].content)).not.toContain('narrow the command');
	});

	it('keeps a quarter of a small window, and tells the model to ask the user about a paste', () => {
		const msgs = [sys('p'), user('q'), tool('{"row":1}\n'.repeat(200_000), 'mcp')];
		fitMessagesToBudget(msgs, 32768, { reserveOutput: 8192 });
		expect(estimateTokens(String(msgs[2].content))).toBeLessThanOrEqual(
			Math.floor((32768 - 8192) * 0.25) + 100
		);
		const pasted = [sys('p'), user('x\n'.repeat(500_000))];
		fitMessagesToBudget(pasted, 32768, { reserveOutput: 8192 });
		expect(String(pasted[1].content)).toContain('Ask the user for the part you need');
	});

	it('still stubs after cutting when the cut alone does not fit', () => {
		const msgs = [
			sys('p'),
			user('q'),
			...Array.from({ length: 6 }, (_, i) => tool('o'.repeat(20_000), `old${i}`)),
			tool('r1', 'r1'),
			tool('r2', 'r2'),
			tool('n'.repeat(400_000), 'new')
		];
		const info = fitMessagesToBudget(msgs, 32768, { reserveOutput: 8192 });
		expect(info!.truncatedMessages).toBeGreaterThan(0);
		expect(info!.trimmedTools).toBe(true);
		expect(fits(msgs, 32768, 8192)).toBe(true);
	});

	it('drops oldest turns while keeping system + recent pairs', () => {
		const msgs: ChatMessage[] = [sys('system prompt')];
		// 30 turns of moderately sized content -> over budget by count.
		for (let i = 0; i < 30; i++) {
			msgs.push(user(`u${i} ` + 'a'.repeat(3000)));
			msgs.push(asst(`a${i} ` + 'b'.repeat(3000)));
		}
		const lastUser = `u29 ` + 'a'.repeat(3000);
		const info = fitMessagesToBudget(msgs, 32768, { reserveOutput: 8192 });
		expect(info).not.toBeNull();
		expect(info!.droppedTurns).toBeGreaterThan(0);
		expect(fits(msgs, 32768, 8192)).toBe(true);
		// System prompt preserved at the front (note folded into it).
		expect(msgs[0].role).toBe('system');
		expect(String(msgs[0].content)).toContain('system prompt');
		// Most recent user turn preserved.
		expect(msgs.some((m) => m.content === lastUser)).toBe(true);
		// The drop note was recorded (folded into the system message).
		expect(msgs.some((m) => String(m.content).includes(DROPPED_TURNS_NOTE))).toBe(true);
		// Critically: no SECOND system message — Qwen-style templates reject
		// any system message that isn't the very first.
		expect(msgs.filter((m) => m.role === 'system').length).toBe(1);
	});

	it("keeps a long agent turn's question, which is its only user message", () => {
		// One research turn: the question, then nothing but tool rounds.
		const question = 'Research how heat pumps work and make a PDF of it.';
		const msgs: ChatMessage[] = [sys('system prompt'), user(question)];
		for (let i = 0; i < 20; i++) {
			msgs.push({
				role: 'assistant',
				content: 'b'.repeat(2000),
				tool_calls: [
					{ id: `c${i}`, type: 'function', function: { name: 'fetch_url', arguments: '{}' } }
				]
			});
			msgs.push(tool('page ' + 'c'.repeat(3000), `c${i}`));
		}
		const info = fitMessagesToBudget(msgs, 32768, { reserveOutput: 16384 });
		expect(info!.droppedTurns).toBeGreaterThan(0);
		expect(
			msgs
				.filter((m) => m.role === 'user' && m.content !== DROPPED_TURNS_NOTE)
				.map((m) => m.content)
		).toEqual([question]);
		expect(msgs[0].content).toBe('system prompt');
		expect(msgs[1].content).toBe(DROPPED_TURNS_NOTE);
		expect(msgs[2].content).toBe(question);
	});

	it('folds the drop note into the first message as user when there is no system message', () => {
		const msgs: ChatMessage[] = [];
		for (let i = 0; i < 30; i++) {
			msgs.push(user('u' + 'a'.repeat(3000)));
			msgs.push(asst('a' + 'b'.repeat(3000)));
		}
		const info = fitMessagesToBudget(msgs, 32768, { reserveOutput: 8192 });
		expect(info!.droppedTurns).toBeGreaterThan(0);
		// No system message existed, so no system message should be introduced.
		expect(msgs.filter((m) => m.role === 'system').length).toBe(0);
		expect(msgs[0].content).toBe(DROPPED_TURNS_NOTE);
	});

	it('drops turns with headroom, so the next calls in the turn fit without dropping', () => {
		const msgs: ChatMessage[] = [sys('system prompt')];
		for (let i = 0; i < 30; i++) {
			msgs.push(user(`u${i} ` + 'a'.repeat(3000)));
			msgs.push(asst(`a${i} ` + 'b'.repeat(3000)));
		}
		const first = fitMessagesToBudget(msgs, 32768, { reserveOutput: 8192 });
		expect(first!.droppedTurns).toBeGreaterThan(0);
		// Calibration is 1.5 by default: the budget the fit aims at.
		const budget = Math.floor((32768 - 8192) / getTokenCalibration());
		expect(estimateMessagesTokens(msgs)).toBeLessThanOrEqual(Math.floor(budget * 0.8));

		// The turn goes on: a tool round adds a call and its result.
		const system = msgs[0];
		const firstKept = msgs[1];
		msgs.push({
			role: 'assistant',
			content: '',
			tool_calls: [{ id: 'c1', type: 'function', function: { name: 'read', arguments: '{}' } }]
		});
		msgs.push(tool('r'.repeat(2000), 'c1'));
		expect(fitMessagesToBudget(msgs, 32768, { reserveOutput: 8192 })).toBeNull();
		// The prompt's start is untouched, so the server can reuse its cache.
		expect(msgs[0]).toBe(system);
		expect(msgs[1]).toBe(firstKept);
	});

	it('adds the drop note once, however many drops there are', () => {
		const msgs: ChatMessage[] = [sys('system prompt')];
		const turn = (i: number) => {
			msgs.push(user(`u${i} ` + 'a'.repeat(3000)));
			msgs.push(asst(`a${i} ` + 'b'.repeat(3000)));
		};
		for (let i = 0; i < 30; i++) turn(i);
		fitMessagesToBudget(msgs, 32768, { reserveOutput: 8192 });
		// System prompt stays untouched (preserves prompt KV cache); drop note sits right after it.
		expect(msgs[0].content).toBe('system prompt');
		expect(msgs[1].content).toBe(DROPPED_TURNS_NOTE);
		// Enough new turns to need a second drop.
		for (let i = 30; i < 50; i++) turn(i);
		const second = fitMessagesToBudget(msgs, 32768, { reserveOutput: 8192 });
		expect(second!.droppedTurns).toBeGreaterThan(0);
		expect(msgs[0].content).toBe('system prompt');
		expect(msgs[1].content).toBe(DROPPED_TURNS_NOTE);
		expect(msgs.filter((m) => m.content === DROPPED_TURNS_NOTE)).toHaveLength(1);
	});

	it('keeps a single drop note when there is no system message to hold it', () => {
		const msgs: ChatMessage[] = [];
		const turn = (i: number) => {
			msgs.push(user(`u${i} ` + 'a'.repeat(3000)));
			msgs.push(asst(`a${i} ` + 'b'.repeat(3000)));
		};
		for (let i = 0; i < 30; i++) turn(i);
		fitMessagesToBudget(msgs, 32768, { reserveOutput: 8192 });
		for (let i = 30; i < 50; i++) turn(i);
		fitMessagesToBudget(msgs, 32768, { reserveOutput: 8192 });
		expect(msgs[0].content).toBe(DROPPED_TURNS_NOTE);
		expect(msgs.filter((m) => m.content === DROPPED_TURNS_NOTE).length).toBe(1);
	});

	it('always satisfies the budget post-condition, even pathologically', () => {
		const msgs: ChatMessage[] = [sys('x'.repeat(200_000))];
		for (let i = 0; i < 10; i++) msgs.push(user('y'.repeat(200_000)));
		const info = fitMessagesToBudget(msgs, 8192, { reserveOutput: 2048 });
		expect(info).not.toBeNull();
		expect(estimateMessagesTokens(msgs)).toBeLessThanOrEqual(8192 - 2048);
	});

	it('keeps a parallel round of tool calls whole when it drops turns', () => {
		// One round of nine reads, as the model sends them in parallel: one
		// assistant message carrying every call, then the nine results. Only
		// the results fit in the protected tail, so the calls message was
		// dropped as an old turn and every result went with it as an orphan —
		// the model saw none of its reads and read them all again, round after
		// round (#1022).
		const ids = Array.from({ length: 9 }, (_, i) => `read_${i}`);
		const msgs: ChatMessage[] = [
			// A Code system prompt and tool list run to about 10K tokens.
			sys('p'.repeat(35_000)),
			user('Read every file, then summarise them.'),
			{
				role: 'assistant',
				content: '',
				tool_calls: [
					{ id: 'ls', type: 'function', function: { name: 'fs_list_dir', arguments: '{}' } }
				]
			},
			tool('a.py b.py c.py', 'ls'),
			{
				role: 'assistant',
				content: '',
				tool_calls: ids.map((id) => ({
					id,
					type: 'function' as const,
					function: { name: 'fs_read_text', arguments: `{"path":"${id}.py"}` }
				}))
			},
			...ids.map((id) => tool(`${id} `.repeat(3_000), id))
		];
		// A Code turn reserves the file-write cap, half of a 64K window.
		const info = fitMessagesToBudget(msgs, 65536, { reserveOutput: 32768 });
		expect(info).not.toBeNull();
		const calls = msgs.find((m) => m.tool_calls?.length === 9);
		expect(calls).toBeDefined();
		// Every read is still answered — whole, cut or stubbed, but there.
		for (const id of ids) {
			expect(msgs.some((m) => m.role === 'tool' && m.tool_call_id === id)).toBe(true);
		}
		// The newest reads keep text the model can use, not just stubs.
		const whole = msgs.filter(
			(m) => m.role === 'tool' && !String(m.content).startsWith('[Trimmed:')
		);
		expect(whole.length).toBeGreaterThan(0);
		expect(msgs.some((m) => m.role === 'user')).toBe(true);
		expect(estimateMessagesTokens(msgs)).toBeLessThanOrEqual((65536 - 32768) / 1.5);
	});

	it('removes tool results orphaned by dropped turns', () => {
		const msgs: ChatMessage[] = [sys('p')];
		// Old assistant tool call + result that will be dropped, then many turns.
		msgs.push(asst('calling'));
		msgs.push(tool('orphan result', 'call_old'));
		for (let i = 0; i < 30; i++) {
			msgs.push(user('u' + 'a'.repeat(3000)));
			msgs.push(asst('a' + 'b'.repeat(3000)));
		}
		fitMessagesToBudget(msgs, 32768, { reserveOutput: 8192 });
		// The orphaned tool result (no surviving assistant tool_call) is gone.
		expect(msgs.some((m) => m.role === 'tool' && m.tool_call_id === 'call_old')).toBe(false);
	});
});

describe('token calibration', () => {
	it('keeps one correction per backend', () => {
		// A dense remote tokenizer must not move a local model's estimate.
		recordTokenCalibration(1000, 3000, 'http://box|big-model');
		expect(getTokenCalibration('http://box|big-model')).toBeCloseTo(3.0, 5);
		expect(getTokenCalibration('local:Qwen3.5-9B.gguf')).toBe(1.5);
		expect(getTokenCalibration()).toBe(1.5);
	});

	it('fits with the backend it is given', () => {
		recordTokenCalibration(1000, 3000, 'dense');
		const turns = (): ChatMessage[] => {
			const out: ChatMessage[] = [sys('system prompt')];
			for (let i = 0; i < 30; i++) out.push(user(`u${i} ` + 'a'.repeat(2000)), asst('b'));
			return out;
		};
		const plain = turns();
		const dense = turns();
		fitMessagesToBudget(plain, 32768, { reserveOutput: 8192 });
		fitMessagesToBudget(dense, 32768, { reserveOutput: 8192, calibrationKey: 'dense' });
		// The denser backend's budget is tighter, so it keeps less.
		expect(estimateMessagesTokens(dense)).toBeLessThan(estimateMessagesTokens(plain));
		expect(estimateMessagesTokens(dense)).toBeLessThanOrEqual(Math.floor((32768 - 8192) / 3));
	});

	it('adopts a higher observed ratio immediately', () => {
		// Estimate said 1000, server actually counted 2000 -> ratio 2.0.
		recordTokenCalibration(1000, 2000);
		expect(getTokenCalibration()).toBeCloseTo(2.0, 5);
	});

	it('never drops below 1.0 even when the estimate over-counts', () => {
		recordTokenCalibration(2000, 1000); // ratio 0.5, clamped to 1.0
		expect(getTokenCalibration()).toBeGreaterThanOrEqual(1.0);
	});

	it('eases decreases in gradually rather than dropping instantly', () => {
		recordTokenCalibration(1000, 3000); // jump up to 3.0
		expect(getTokenCalibration()).toBeCloseTo(3.0, 5);
		recordTokenCalibration(1000, 1000); // ratio 1.0, should ease down, not snap
		expect(getTokenCalibration()).toBeGreaterThan(1.0);
		expect(getTokenCalibration()).toBeLessThan(3.0);
	});

	it('makes the effective budget stricter so dense content is trimmed harder', () => {
		const build = () => {
			const m: ChatMessage[] = [sys('p')];
			for (let i = 0; i < 12; i++) m.push(user('a'.repeat(2000)), asst('b'.repeat(2000)));
			return m;
		};
		const low = build();
		fitMessagesToBudget(low, 32768, { reserveOutput: 8192 });
		const lowEst = estimateMessagesTokens(low);

		resetTokenCalibration();
		recordTokenCalibration(1000, 3000); // calibration jumps to 3.0
		const high = build();
		fitMessagesToBudget(high, 32768, { reserveOutput: 8192 });
		const highEst = estimateMessagesTokens(high);

		// Higher calibration -> stricter effective budget -> smaller result.
		expect(highEst).toBeLessThan(lowEst);
	});
});

describe('parseContextOverflow', () => {
	it('extracts exact token counts from a llama-server 400 body', () => {
		const body =
			'Server error: {"error":{"code":400,"message":"request (33101 tokens) exceeds the available context size (32768 tokens), try increasing it","type":"exceed_context_size_error","n_prompt_tokens":33101,"n_ctx":32768}}';
		const parsed = parseContextOverflow(body);
		expect(parsed).toEqual({ promptTokens: 33101, contextSize: 32768, lowerBound: false });
	});

	it('falls back to the human-readable numbers when fields are absent', () => {
		const body = 'request (40000 tokens) exceeds the available context size (32768 tokens)';
		expect(parseContextOverflow(body)).toEqual({
			promptTokens: 40000,
			contextSize: 32768,
			lowerBound: false
		});
	});

	it('reads a vLLM 400 body, whose count is only a lower bound', () => {
		const body =
			'Server error: {"error":{"message":"This model\'s maximum context length is 262144 tokens. However, you requested 65536 output tokens and your prompt contains at least 196609 input tokens, for a total of at least 262145 tokens. Please reduce the length of the input prompt or the number of requested output tokens. (parameter=input_tokens, value=196609)","type":"BadRequestError","param":"input_tokens","code":400}}';
		expect(parseContextOverflow(body)).toEqual({
			promptTokens: 196609,
			contextSize: 262144,
			lowerBound: true
		});
	});

	it('reads the older vLLM wording, which gives the exact count', () => {
		const body =
			"This model's maximum context length is 32768 tokens. However, you requested 40000 tokens (36000 in the messages, 4000 in the completion).";
		expect(parseContextOverflow(body)).toEqual({
			promptTokens: 36000,
			contextSize: 32768,
			lowerBound: false
		});
	});

	it('returns null for unrelated errors', () => {
		expect(parseContextOverflow('Server error: some other failure')).toBeNull();
	});
});

describe('trimOldToolMessages, what it leaves alone', () => {
	const round = (calls: { id: string; name: string; args?: string }[]): ChatMessage => ({
		role: 'assistant',
		content: '',
		tool_calls: calls.map((c) => ({
			id: c.id,
			type: 'function' as const,
			function: { name: c.name, arguments: c.args ?? '{}' }
		}))
	});

	it('stubs other results before ones the model recalled, and never a tiny one', () => {
		const answer = 'deploy.log:612: [0611] release token: TOKEN-4be2';
		const msgs: ChatMessage[] = [
			sys('s'),
			user('go'),
			round([
				{ id: 'k1', name: 'recall_result', args: '{"id":"r8"}' },
				{ id: 'k2', name: 'recall_result', args: '{"id":"r6"}' }
			]),
			tool(answer, 'k1'),
			tool('R'.repeat(6_000), 'k2'),
			round([
				{ id: 'f1', name: 'fs_read_text', args: '{"path":"a.py"}' },
				{ id: 'f2', name: 'fs_read_text', args: '{"path":"b.py"}' },
				{ id: 'f3', name: 'fs_read_text', args: '{"path":"c.py"}' },
				{ id: 'f4', name: 'fs_read_text', args: '{"path":"d.py"}' }
			]),
			tool('F'.repeat(4_000), 'f1'),
			tool('F'.repeat(4_000), 'f2'),
			tool('F'.repeat(4_000), 'f3'),
			tool('F'.repeat(4_000), 'f4')
		];
		// Room to keep the recalls once the older read is stubbed.
		const budget = estimateMessagesTokens(msgs) - 1_000;
		expect(trimOldToolMessages(msgs, { budget })).toBe(true);
		expect((msgs[6].content as string).startsWith('[Trimmed')).toBe(true);
		expect(msgs[4].content).toBe('R'.repeat(6_000));
		// Even with no budget left to reach, the one-line answer stays.
		trimOldToolMessages(msgs, { budget: 0 });
		expect(msgs[3].content).toBe(answer);
	});

	it('does not stub a stub again', () => {
		const archive = new RecallArchive();
		const msgs: ChatMessage[] = [
			sys('s'),
			user('go'),
			round(['a', 'b', 'c', 'd', 'e'].map((id) => ({ id, name: 'fs_read_text' }))),
			...['a', 'b', 'c', 'd', 'e'].map((id) => tool(id.repeat(8_000), id))
		];
		trimOldToolMessages(msgs, { budget: 0, archive });
		const first = msgs.map((m) => m.content);
		expect(trimOldToolMessages(msgs, { budget: 0, archive })).toBe(false);
		expect(msgs.map((m) => m.content)).toEqual(first);
	});
});

describe('fitMessagesToBudget and the system prompt', () => {
	it('shortens a long user message before touching the system prompt', () => {
		const prompt = 'Instructions. '.repeat(400);
		const msgs = [sys(prompt), user('x'.repeat(40_000))];
		const info = fitMessagesToBudget(msgs, 8192, { reserveOutput: 2048 });
		expect(info!.truncatedSystem).toBe(false);
		expect(msgs[0].content).toBe(prompt);
	});

	it('cuts the system prompt only when it alone does not fit, and says so', () => {
		// A new chat whose instructions outgrow the context.
		const msgs = [sys('Instructions. '.repeat(4000)), user('hello')];
		const info = fitMessagesToBudget(msgs, 8192, { reserveOutput: 2048 });
		expect(info!.truncatedSystem).toBe(true);
		expect(msgs[1].content).toBe('hello');
		expect(describeContextManaged(info!)).toContain('Settings → Inference → Context Size');
	});

	it('removes tool results, however small, before it cuts the system prompt', () => {
		// The newest round is protected from the earlier stages, and none of
		// its results is big enough to halve: they used to rank below the
		// system prompt, which was cut while they all stayed.
		const prompt = 'Instructions. '.repeat(500);
		const ids = Array.from({ length: 10 }, (_, i) => `c${i}`);
		const msgs: ChatMessage[] = [
			sys(prompt),
			user('Read all ten files.'),
			{
				role: 'assistant',
				content: '',
				tool_calls: ids.map((id) => ({
					id,
					type: 'function' as const,
					function: { name: 'fs_read_text', arguments: '{}' }
				}))
			},
			...ids.map((id) => tool('y'.repeat(3_500), id))
		];
		const info = fitMessagesToBudget(msgs, 8192, { reserveOutput: 2048 });
		expect(info!.truncatedSystem).toBe(false);
		expect(msgs[0].content).toBe(prompt);
		expect(msgs[1].content).toBe('Read all ten files.');
		const removed = msgs.filter((m) => m.content === '[Removed to fit context.]');
		expect(removed.length).toBeGreaterThan(0);
		expect(removed.every((m) => m.role === 'tool')).toBe(true);
	});

	it('gives the results it removes or halves a recall id, with the whole text kept', () => {
		const ids = Array.from({ length: 10 }, (_, i) => `c${i}`);
		const big = 'B'.repeat(20_000);
		const msgs: ChatMessage[] = [
			sys('Instructions. '.repeat(500)),
			user('Read all ten files.'),
			{
				role: 'assistant',
				content: '',
				tool_calls: ids.map((id) => ({
					id,
					type: 'function' as const,
					function: { name: 'fs_read_text', arguments: `{"path":"${id}.py"}` }
				}))
			},
			...ids.map((id, i) => tool(i === 0 ? big : `${id} `.repeat(1_000), id))
		];
		const archive = new RecallArchive();
		const info = fitMessagesToBudget(msgs, 8192, { reserveOutput: 2048, archive });
		expect(info!.forced).toBe(true);
		const removed = msgs.filter(
			(m) => typeof m.content === 'string' && m.content.startsWith('[Removed to fit context.')
		);
		expect(removed.length).toBeGreaterThan(0);
		for (const m of removed) {
			const id = /recall_result id="(r\d+)"/.exec(m.content as string)![1];
			expect(archive.get(id)!.text).toMatch(/^c\d+ c\d+ /);
		}
		// The big one, halved or removed, is archived whole.
		const kept = [...Array(archive.size)].map((_, i) => archive.get(`r${i + 1}`)!);
		expect(kept.some((r) => r.text === big && r.call === 'fs_read_text(c0.py)')).toBe(true);
	});

	it('leaves a bare marker when there is no archive', () => {
		const msgs: ChatMessage[] = [
			sys('Instructions. '.repeat(500)),
			user('earlier'),
			asst('a'.repeat(3_000)),
			asst('b'.repeat(3_000)),
			user('now')
		];
		fitMessagesToBudget(msgs, 4096, { reserveOutput: 1024 });
		expect(msgs.some((m) => m.content === '[Removed to fit context.]')).toBe(true);
	});

	it('cuts the system prompt before the question it is answering', () => {
		// An older exchange goes first, the system prompt next, the question last.
		const question = 'q'.repeat(2_500);
		const msgs = [
			sys('Instructions. '.repeat(2000)),
			user('earlier question'),
			asst('a'.repeat(2_500)),
			user(question)
		];
		const info = fitMessagesToBudget(msgs, 8192, { reserveOutput: 2048 });
		expect(info!.truncatedSystem).toBe(true);
		expect(msgs[3].content).toBe(question);
	});
});

describe('describeContextManaged', () => {
	it('does not claim history was compacted when only one message was shortened', () => {
		const text = describeContextManaged({
			kind: 'fit',
			forced: false,
			trimmedTools: false,
			truncatedMessages: 1,
			droppedTurns: 0,
			beforeEst: 10000,
			afterEst: 5000
		});
		expect(text).toBe("Shortened a long message to fit the model's context.");
	});

	it('does not claim history was compacted when only tool results were cut', () => {
		const text = describeContextManaged({
			kind: 'fit',
			forced: false,
			trimmedTools: true,
			truncatedMessages: 1,
			droppedTurns: 0,
			beforeEst: 283576,
			afterEst: 85309
		});
		expect(text).toBe(
			"Shortened a long message and older tool results to fit the model's context."
		);
	});

	it('mentions each action taken', () => {
		const text = describeContextManaged({
			kind: 'fit',
			forced: false,
			trimmedTools: true,
			truncatedMessages: 2,
			droppedTurns: 3,
			beforeEst: 40000,
			afterEst: 20000
		});
		expect(text).toContain('dropped 3');
		expect(text).toContain('truncated 2');
		expect(text).toContain('tool results');
	});
});

describe('loaded skills survive trimming', () => {
	const skill = (name: string) =>
		`<skill_content name="${name}">\n${'Follow these steps. '.repeat(400)}\n</skill_content>`;

	it('never stubs a tool result holding a skill', () => {
		const msgs = [
			tool(skill('deploy'), 's'),
			tool('x'.repeat(4000), 'a'),
			tool('b'),
			tool('c'),
			tool('d')
		];
		trimOldToolMessages(msgs);
		expect(msgs[0].content).toBe(skill('deploy'));
		expect(msgs[1].content as string).toContain('[Trimmed:');
	});

	it('leaves a skill whole when the fit truncates oversized messages', () => {
		const msgs = [sys('s'), user(skill('deploy')), asst('ok'), user('x'.repeat(40_000))];
		fitMessagesToBudget(msgs, 6000, { reserveOutput: 500 });
		expect(msgs.some((m) => m.content === skill('deploy'))).toBe(true);
	});
});

describe('trimming with a recall archive', () => {
	const call = (id: string, command: string): ChatMessage => ({
		role: 'assistant',
		content: '',
		tool_calls: [
			{
				id,
				type: 'function',
				function: { name: 'run_command', arguments: JSON.stringify({ command }) }
			}
		]
	});
	const run = (id: string, body: string): ChatMessage[] => [
		call(id, `cmd ${id}`),
		tool(`Exit code: 1 (9ms)\nE   AssertionError: boom ${id}\n${body}`, id)
	];

	it('keeps what it stubs, and says how to get it back', () => {
		const msgs: ChatMessage[] = [
			sys('p'),
			user('go'),
			...run('a', 'x'.repeat(40_000)),
			...run('b', 'y'.repeat(40_000)),
			...run('c', 'recent'),
			...run('d', 'recent'),
			...run('e', 'recent')
		];
		const before = msgs.map((m) => m.content);
		const archive = new RecallArchive();
		const info = fitMessagesToBudget(msgs, 32768, { reserveOutput: 8192, archive });
		expect(info?.trimmedTools).toBe(true);
		const i = msgs.findIndex((m) => String(m.content).startsWith('[Trimmed to free context'));
		expect(i).toBeGreaterThan(0);
		const stub = String(msgs[i].content);
		expect(stub).toContain('the result of run_command(cmd ');
		expect(stub).toContain('Exit code 1');
		expect(stub).toContain('First error (AssertionError)');
		// The archive holds the result exactly as it was before the fit.
		const id = /recall_result id="(r\d+)"/.exec(stub)![1];
		expect(archive.get(id)!.text).toBe(before[i]);
	});

	it('points a cut result at its whole text, and keeps one id when it is stubbed later', () => {
		const msgs: ChatMessage[] = [sys('p'), user('go'), ...run('big', 'z'.repeat(200_000))];
		const archive = new RecallArchive();
		fitMessagesToBudget(msgs, 32768, { reserveOutput: 8192, archive });
		const cut = String(msgs[3].content);
		expect(cut).toContain('Exact full text: recall_result id="r1".');
		expect(archive.get('r1')!.text.length).toBeGreaterThan(200_000);
		// Later rounds push it out of the protected tail: the stub keeps r1.
		msgs.push(...run('n1', 'q'), ...run('n2', 'q'), ...run('n3', 'q'));
		trimOldToolMessages(msgs, { archive });
		expect(String(msgs[3].content)).toContain('recall_result id="r1"');
		expect(archive.size).toBe(1);
	});
});

describe('dropping a long turn keeps what the user read and chose', () => {
	const round = (i: number, text: string, name = 'fetch_url'): ChatMessage => ({
		role: 'assistant',
		content: text,
		tool_calls: [{ id: `c${i}`, type: 'function', function: { name, arguments: '{}' } }]
	});
	const answer = 'No, I have not run out of turns. I stopped to check in.';

	/** A turn that answers its question, asks the user, then does a lot of tool work. */
	function longTurn(): ChatMessage[] {
		const msgs: ChatMessage[] = [
			sys('system prompt'),
			user('Plan the library.'),
			asst('Earlier answer ' + 'e'.repeat(3000)),
			user('are you saying you ran out of turns?'),
			round(0, answer, 'ask_user_question'),
			tool('The user chose: keep going and automerge.', 'c0'),
			round(1, 'Understood. I will keep going.')
		];
		// Small results, which a stub would not shrink: only a drop makes room.
		msgs.push(tool('ok ' + 'c'.repeat(100), 'c1'));
		for (let i = 2; i < 300; i++) {
			msgs.push(round(i, ''));
			msgs.push(tool('ok ' + 'c'.repeat(100), `c${i}`));
		}
		return msgs;
	}

	it('keeps the text of a dropped round as a plain assistant message', () => {
		const msgs = longTurn();
		const info = fitMessagesToBudget(msgs, 32768, { reserveOutput: 16384 });
		expect(info!.droppedTurns).toBeGreaterThan(0);
		expect(info!.forced).toBe(false);
		const kept = msgs.find((m) => m.content === 'Understood. I will keep going.');
		expect(kept).toEqual({ role: 'assistant', content: 'Understood. I will keep going.' });
		// Its result went with the call.
		expect(msgs.some((m) => m.tool_call_id === 'c1')).toBe(false);
	});

	it("keeps an ask_user_question round and the user's answer whole", () => {
		const msgs = longTurn();
		fitMessagesToBudget(msgs, 32768, { reserveOutput: 16384 });
		const ask = msgs.findIndex((m) => m.tool_calls?.[0]?.id === 'c0');
		expect(msgs[ask].content).toBe(answer);
		expect(msgs[ask + 1]).toEqual(tool('The user chose: keep going and automerge.', 'c0'));
	});

	it('still drops older turns, which ended on their own answer', () => {
		const msgs = longTurn();
		fitMessagesToBudget(msgs, 32768, { reserveOutput: 16384 });
		expect(msgs.some((m) => String(m.content).startsWith('Earlier answer'))).toBe(false);
	});

	it("never stubs the user's answer to a question", () => {
		const msgs = longTurn();
		msgs[7] = tool('page ' + 'c'.repeat(3000), 'c1');
		trimOldToolMessages(msgs);
		expect(msgs.find((m) => m.tool_call_id === 'c0')!.content).toBe(
			'The user chose: keep going and automerge.'
		);
		expect(String(msgs.find((m) => m.tool_call_id === 'c1')!.content)).toMatch(/^\[Trimmed/);
	});

	it('drops the kept texts too, oldest first, when they alone keep it over', () => {
		const msgs: ChatMessage[] = [sys('system prompt'), user('Write the report.')];
		for (let i = 0; i < 20; i++) {
			msgs.push(round(i, `t${i} ` + 'b'.repeat(3000)));
			msgs.push(tool('page ' + 'c'.repeat(300), `c${i}`));
		}
		const info = fitMessagesToBudget(msgs, 32768, { reserveOutput: 16384 });
		expect(info!.droppedTurns).toBeGreaterThan(0);
		expect(info!.forced).toBe(false);
		const texts = msgs.filter((m) => m.role === 'assistant').map((m) => String(m.content));
		// The oldest went first.
		expect(texts.some((t) => t.startsWith('t0 '))).toBe(false);
		expect(texts.some((t) => t.startsWith('t19 '))).toBe(true);
	});
});
