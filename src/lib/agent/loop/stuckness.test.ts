import { describe, it, expect } from 'vitest';
import {
	ERROR_STREAK_HINT_THRESHOLD,
	ERROR_STREAK_STOP_THRESHOLD,
	IDENTICAL_REPEAT_HINT_THRESHOLD,
	IDENTICAL_REPEAT_STOP_THRESHOLD,
	PING_PONG_HINT_CALLS,
	PING_PONG_STOP_CALLS,
	StucknessState,
	stableJson
} from './stuckness';

const HINT_MARKER = '[Haruspex hint]';

describe('stableJson', () => {
	it('serializes plain objects with sorted keys recursively', () => {
		expect(stableJson({ b: 2, a: { d: 4, c: 3 } })).toBe(stableJson({ a: { c: 3, d: 4 }, b: 2 }));
	});

	it('preserves array order and skips undefined keys', () => {
		expect(stableJson([2, 1])).not.toBe(stableJson([1, 2]));
		expect(stableJson({ a: 1, b: undefined })).toBe(stableJson({ a: 1 }));
	});
});

describe('StucknessState identical repeats', () => {
	it('hints on the second identical run_command (tailored) and latches on the third', () => {
		const s = new StucknessState();
		const first = s.recordToolCall(
			{ name: 'run_command', arguments: { command: './my-gui' } },
			'Exit code: 0 — command succeeded'
		);
		expect(first).not.toContain(HINT_MARKER);
		expect(s.pendingStuck()).toBeNull();

		const second = s.recordToolCall(
			{ name: 'run_command', arguments: { command: ' ./my-gui ' } },
			'Exit code: 0 — command succeeded'
		);
		expect(second).toContain(HINT_MARKER);
		expect(second).toContain('run this exact command 2 times');
		expect(s.pendingStuck()).toBeNull();

		const third = s.recordToolCall(
			{ name: 'run_command', arguments: { command: './my-gui' } },
			'Exit code: 0 — command succeeded'
		);
		// Hint suppressed once latched
		expect(third).not.toContain(HINT_MARKER);
		expect(s.pendingStuck()).toEqual({
			reason: 'repeated_tool',
			detail: 'repeated run_command with the same arguments 3 times in a row'
		});
	});

	it('catches identical repeats on any tool with canonical key-order matching', () => {
		const s = new StucknessState();
		s.recordToolCall({ name: 'fs_edit_text', arguments: { path: 'a.ts', old_str: 'x' } }, 'ok');
		const second = s.recordToolCall(
			{ name: 'fs_edit_text', arguments: { old_str: 'x', path: 'a.ts' } },
			'ok'
		);
		expect(second).toContain(HINT_MARKER);
		expect(second).toContain('called fs_edit_text with the same arguments twice');
		expect(s.pendingStuck()).toBeNull();

		const third = s.recordToolCall(
			{ name: 'fs_edit_text', arguments: { path: 'a.ts', old_str: 'x' } },
			'ok'
		);
		expect(third).not.toContain(HINT_MARKER);
		expect(s.pendingStuck()).toEqual({
			reason: 'repeated_tool',
			detail: `repeated fs_edit_text with the same arguments ${IDENTICAL_REPEAT_STOP_THRESHOLD} times in a row`
		});
	});

	it('resets the identical repeat streak when a different call runs in between', () => {
		const s = new StucknessState();
		for (let i = 0; i < IDENTICAL_REPEAT_HINT_THRESHOLD - 1; i++) {
			s.recordToolCall({ name: 'run_command', arguments: { command: 'npm test' } }, 'ok');
		}
		s.recordToolCall({ name: 'fs_read_text', arguments: { path: 'foo.ts' } }, 'ok');
		const again = s.recordToolCall(
			{ name: 'run_command', arguments: { command: 'npm test' } },
			'ok'
		);
		expect(again).not.toContain(HINT_MARKER);
		expect(s.pendingStuck()).toBeNull();
	});
});

describe('StucknessState ping-pong detector', () => {
	const callA = { name: 'fs_read_text', arguments: { path: 'a.ts' } };
	const callB = { name: 'fs_edit_text', arguments: { path: 'a.ts', old_str: 'x', new_str: 'y' } };

	it('hints at 4 alternating calls [A,B,A,B] and latches at 6 [A,B,A,B,A,B]', () => {
		const s = new StucknessState();
		let out = '';
		for (let i = 0; i < PING_PONG_HINT_CALLS; i++) {
			out = s.recordToolCall(i % 2 === 0 ? callA : callB, 'ok');
		}
		expect(out).toContain(HINT_MARKER);
		expect(out).toContain('alternating between the same two calls (fs_read_text and fs_edit_text)');
		expect(s.pendingStuck()).toBeNull();

		s.recordToolCall(callA, 'ok');
		expect(s.pendingStuck()).toBeNull();

		const sixth = s.recordToolCall(callB, 'ok');
		expect(sixth).not.toContain(HINT_MARKER);
		expect(s.pendingStuck()).toEqual({
			reason: 'ping_pong',
			detail: 'alternating between fs_read_text and fs_edit_text without progress'
		});
	});

	it('does not trigger when a third call breaks the alternation', () => {
		const s = new StucknessState();
		for (let i = 0; i < PING_PONG_STOP_CALLS - 1; i++) {
			s.recordToolCall(i % 2 === 0 ? callA : callB, 'ok');
		}
		const third = s.recordToolCall({ name: 'fs_grep', arguments: { pattern: 'foo' } }, 'ok');
		expect(third).not.toContain(HINT_MARKER);
		expect(s.pendingStuck()).toBeNull();
	});
});

describe('StucknessState consecutive error streak', () => {
	it('preserves run_python tailored hint at 3 failures and latches at 6 across mixed tools', () => {
		const s = new StucknessState();
		expect(
			s.recordToolCall({ name: 'run_python', arguments: { code: '1' } }, 'Error: NameError')
		).not.toContain(HINT_MARKER);
		expect(
			s.recordToolCall(
				{ name: 'run_python', arguments: { code: '2' } },
				'Lint failed before running (ruff caught 1 issue).'
			)
		).not.toContain(HINT_MARKER);

		const third = s.recordToolCall(
			{ name: 'run_python', arguments: { code: '3' } },
			'Error: TypeError'
		);
		expect(third).toContain('3th consecutive run_python failure');
		expect(s.pendingStuck()).toBeNull();

		const fourth = s.recordToolCall(
			{ name: 'fs_edit_text', arguments: { path: 'a.ts', old_str: '4' } },
			'{"error":"not found"}'
		);
		expect(fourth).toContain('You have hit 4 consecutive tool errors in this turn');
		expect(s.pendingStuck()).toBeNull();

		s.recordToolCall(
			{ name: 'fs_edit_text', arguments: { path: 'a.ts', old_str: '5' } },
			'{"error":"not found"}'
		);
		expect(s.pendingStuck()).toBeNull();

		const sixth = s.recordToolCall(
			{ name: 'run_command', arguments: { command: 'false' } },
			'Error: exit 1'
		);
		expect(sixth).not.toContain(HINT_MARKER);
		expect(s.pendingStuck()).toEqual({
			reason: 'error_streak',
			detail: `${ERROR_STREAK_STOP_THRESHOLD} consecutive tool errors`
		});
	});

	it('resets the error streak on any successful tool call', () => {
		const s = new StucknessState();
		for (let i = 0; i < ERROR_STREAK_HINT_THRESHOLD - 1; i++) {
			s.recordToolCall({ name: 'run_python', arguments: { code: `${i}` } }, 'Error: boom');
		}
		s.recordToolCall({ name: 'run_python', arguments: { code: 'ok' } }, 'Stdout:\nok');
		const after = s.recordToolCall(
			{ name: 'run_python', arguments: { code: 'again' } },
			'Error: boom again'
		);
		expect(after).not.toContain(HINT_MARKER);
		expect(s.pendingStuck()).toBeNull();
	});

	it('ignores externally blocked web reads (neither incrementing nor resetting)', () => {
		const s = new StucknessState();
		s.recordToolCall({ name: 'fs_edit_text', arguments: { path: 'a' } }, '{"error":"bad"}');
		s.recordToolCall({ name: 'fs_edit_text', arguments: { path: 'b' } }, '{"error":"bad"}');

		// 6 blocked web reads should NOT trip stuckness or reset the existing 2-error count
		for (let i = 0; i < ERROR_STREAK_STOP_THRESHOLD; i++) {
			const blocked = s.recordToolCall(
				{ name: 'fetch_url', arguments: { url: `https://blocked-${i}.test` } },
				'Failed to fetch: 403 Forbidden',
				true
			);
			expect(blocked).not.toContain(HINT_MARKER);
			expect(s.pendingStuck()).toBeNull();
		}

		// The next real error is the 3rd consecutive real error -> hint
		const thirdReal = s.recordToolCall(
			{ name: 'fs_edit_text', arguments: { path: 'c' } },
			'{"error":"bad"}'
		);
		expect(thirdReal).toContain('You have hit 3 consecutive tool errors');
		expect(s.pendingStuck()).toBeNull();
	});
});

describe('StucknessState precedence & reset', () => {
	it('prefers repeated_tool over error_streak when both trigger on the same call and suppresses hints', () => {
		const s = new StucknessState();
		// 3 distinct errors first
		s.recordToolCall({ name: 'fs_edit_text', arguments: { path: '1' } }, '{"error":"e"}');
		s.recordToolCall({ name: 'fs_edit_text', arguments: { path: '2' } }, '{"error":"e"}');
		s.recordToolCall({ name: 'fs_edit_text', arguments: { path: '3' } }, '{"error":"e"}');
		// Now 3 identical failing calls: 3rd is both identicalCount=3 and consecutiveErrors=6
		s.recordToolCall({ name: 'fs_edit_text', arguments: { path: 'same' } }, '{"error":"e"}');
		s.recordToolCall({ name: 'fs_edit_text', arguments: { path: 'same' } }, '{"error":"e"}');
		const sixth = s.recordToolCall(
			{ name: 'fs_edit_text', arguments: { path: 'same' } },
			'{"error":"e"}'
		);
		expect(sixth).not.toContain(HINT_MARKER);
		expect(s.pendingStuck()?.reason).toBe('repeated_tool');
	});

	it('clears all counters and latched state on resetAfterContinue()', () => {
		const s = new StucknessState();
		for (let i = 0; i < IDENTICAL_REPEAT_STOP_THRESHOLD; i++) {
			s.recordToolCall({ name: 'fs_read_text', arguments: { path: 'x' } }, 'ok');
		}
		expect(s.pendingStuck()).not.toBeNull();

		s.resetAfterContinue();
		expect(s.pendingStuck()).toBeNull();
		const next = s.recordToolCall({ name: 'fs_read_text', arguments: { path: 'x' } }, 'ok');
		expect(next).not.toContain(HINT_MARKER);
		expect(s.pendingStuck()).toBeNull();
	});
});
