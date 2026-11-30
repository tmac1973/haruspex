/**
 * Generalized stuckness / doom-loop detection for `runAgentLoop`.
 *
 * Catches three no-progress patterns across all tools:
 *  1. Identical repeats: same tool + canonically equal arguments 3× in a row
 *     (hint at 2, stuck at 3).
 *  2. 2-step ping-pong cycles: alternating A → B → A → B → A → B (hint at 4
 *     calls, stuck at 6 calls).
 *  3. Consecutive tool errors: 6 consecutive tool errors across any tools
 *     (hint at 3–5, stuck at 6), excluding externally blocked web reads so
 *     flaky websites do not trip stuckness.
 *
 * When multiple detectors trigger on the same call, first-triggered wins by
 * priority (identical repeat → ping-pong → error streak) and hints are
 * suppressed once stuck is latched.
 */

import { isToolErrorResult } from '#lib/agent/tools/_helpers.ts';

export type StuckReason = 'repeated_tool' | 'ping_pong' | 'error_streak';

export interface StuckEvent {
	reason: StuckReason;
	detail: string;
}

export const IDENTICAL_REPEAT_HINT_THRESHOLD = 2;
export const IDENTICAL_REPEAT_STOP_THRESHOLD = 3;
export const PING_PONG_HINT_CALLS = 4;
export const PING_PONG_STOP_CALLS = 6;
export const ERROR_STREAK_HINT_THRESHOLD = 3;
export const ERROR_STREAK_STOP_THRESHOLD = 6;

interface RecentCall {
	sig: string;
	name: string;
}

/** Deterministic JSON serialization with recursively sorted plain-object keys. */
export function stableJson(value: unknown): string {
	if (value === null || typeof value !== 'object') return JSON.stringify(value);
	if (Array.isArray(value)) return `[${value.map(stableJson).join(',')}]`;
	const entries = Object.entries(value as Record<string, unknown>)
		.filter(([, v]) => v !== undefined)
		.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
	return `{${entries.map(([k, v]) => `${JSON.stringify(k)}:${stableJson(v)}`).join(',')}}`;
}

function signatureFor(toolName: string, args: Record<string, unknown>): string {
	if (toolName === 'run_command' && typeof args.command === 'string') {
		return `${toolName}:${stableJson({ ...args, command: args.command.trim() })}`;
	}
	return `${toolName}:${stableJson(args)}`;
}

function isPingPong(calls: RecentCall[], count: number): { a: string; b: string } | null {
	if (calls.length < count) return null;
	const slice = calls.slice(-count);
	const a = slice[0];
	const b = slice[1];
	if (a.sig === b.sig) return null;
	for (let i = 2; i < slice.length; i++) {
		const expected = i % 2 === 0 ? a.sig : b.sig;
		if (slice[i].sig !== expected) return null;
	}
	return { a: a.name, b: b.name };
}

function identicalRepeatHint(toolName: string, count: number): string {
	if (toolName === 'run_command') {
		return (
			`\n\n[Haruspex hint] You have run this exact command ${count} times in a row with the same result. ` +
			'A 0 exit code means the command SUCCEEDED even if it printed nothing — GUIs, servers, and many tools produce no stdout. ' +
			'Re-running it will not change anything. Stop and report the result to the user, or take a genuinely different step.'
		);
	}
	return (
		`\n\n[Haruspex hint] You have called ${toolName} with the same arguments twice in a row. ` +
		'Repeating the same call will not produce a new result — try a different approach or report what you found.'
	);
}

function errorStreakHint(toolName: string, count: number): string {
	if (toolName === 'run_python') {
		return (
			`\n\n[Haruspex hint] This is your ${count}th consecutive run_python failure in this turn. ` +
			'Stop and re-evaluate before retrying — do not just resubmit a variation of the same code. ' +
			'Verify your assumptions about the inputs you are working with, or try a fundamentally different approach.'
		);
	}
	return (
		`\n\n[Haruspex hint] You have hit ${count} consecutive tool errors in this turn. ` +
		'Stop and re-evaluate your assumptions before retrying.'
	);
}

export class StucknessState {
	private lastSig: string | null = null;
	private identicalCount = 0;
	private recentCalls: RecentCall[] = [];
	private consecutiveErrors = 0;
	private stuck: StuckEvent | null = null;

	/** Record one completed tool call and return `result` plus any appended hint(s). */
	recordToolCall(
		call: { name: string; arguments: Record<string, unknown> },
		result: string,
		isBlockedWebRead = false
	): string {
		const sig = signatureFor(call.name, call.arguments);
		if (sig === this.lastSig) {
			this.identicalCount++;
		} else {
			this.lastSig = sig;
			this.identicalCount = 1;
		}
		this.recentCalls.push({ sig, name: call.name });
		if (this.recentCalls.length > PING_PONG_STOP_CALLS) {
			this.recentCalls.shift();
		}

		const isErr = !isBlockedWebRead && isToolErrorResult(result);
		if (!isBlockedWebRead) {
			this.consecutiveErrors = isErr ? this.consecutiveErrors + 1 : 0;
		}

		this.latchStuck(call.name);
		if (this.stuck) return result;
		return result + this.collectHints(call.name, isErr);
	}

	private latchStuck(toolName: string): void {
		if (this.stuck) return;
		if (this.identicalCount >= IDENTICAL_REPEAT_STOP_THRESHOLD) {
			this.stuck = {
				reason: 'repeated_tool',
				detail: `repeated ${toolName} with the same arguments ${this.identicalCount} times in a row`
			};
			return;
		}
		const pingPong = isPingPong(this.recentCalls, PING_PONG_STOP_CALLS);
		if (pingPong) {
			this.stuck = {
				reason: 'ping_pong',
				detail: `alternating between ${pingPong.a} and ${pingPong.b} without progress`
			};
			return;
		}
		if (this.consecutiveErrors >= ERROR_STREAK_STOP_THRESHOLD) {
			this.stuck = {
				reason: 'error_streak',
				detail: `${this.consecutiveErrors} consecutive tool errors`
			};
		}
	}

	private collectHints(toolName: string, isErr: boolean): string {
		let hints = '';
		if (this.identicalCount === IDENTICAL_REPEAT_HINT_THRESHOLD) {
			hints += identicalRepeatHint(toolName, this.identicalCount);
		}
		const pingPong = isPingPong(this.recentCalls, PING_PONG_HINT_CALLS);
		if (pingPong) {
			hints +=
				`\n\n[Haruspex hint] You are alternating between the same two calls (${pingPong.a} and ${pingPong.b}) without making progress. ` +
				'Step back and try a different approach.';
		}
		if (isErr && this.consecutiveErrors >= ERROR_STREAK_HINT_THRESHOLD) {
			hints += errorStreakHint(toolName, this.consecutiveErrors);
		}
		return hints;
	}

	/** Return the latched stuck event, or null if the turn is making progress. */
	pendingStuck(): StuckEvent | null {
		return this.stuck;
	}

	/** Clear all counters and latched state after the user chooses to continue. */
	resetAfterContinue(): void {
		this.lastSig = null;
		this.identicalCount = 0;
		this.recentCalls = [];
		this.consecutiveErrors = 0;
		this.stuck = null;
	}
}
