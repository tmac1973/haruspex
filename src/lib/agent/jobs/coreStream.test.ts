import { describe, expect, it } from 'vitest';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import {
	isJobTurnEvent,
	jobRunOfSession,
	JobTurnText,
	type JobTurnEvent
} from '#lib/agent/jobs/coreStream.ts';

const SESSION = 'job-7-run-42';

function token(delta: string, turn = 'job-7-run-42-spec-derive-0'): JobTurnEvent {
	return { type: 'tokenDelta', session_id: SESSION, turn_id: turn, delta, provisional: false };
}

function round(turn = 'job-7-run-42-spec-derive-0'): JobTurnEvent {
	return { type: 'toolRoundStart', session_id: SESSION, turn_id: turn, round: 2 };
}

function done(turn = 'job-7-run-42-spec-derive-0'): JobTurnEvent {
	return { type: 'turnComplete', session_id: SESSION, turn_id: turn, stop_reason: 'stop' };
}

describe('jobRunOfSession', () => {
	it("reads the run from a job turn's session", () => {
		expect(jobRunOfSession('job-7-run-42')).toBe(42);
	});

	it("is null for a chat's or a Code session's", () => {
		expect(jobRunOfSession('conv-1')).toBeNull();
		expect(jobRunOfSession('job-7-run-42-extra')).toBeNull();
	});
});

describe('isJobTurnEvent', () => {
	it("takes a job turn's tokens and leaves a chat's", () => {
		expect(isJobTurnEvent(token('a'))).toBe(true);
		const chat: CoreEvent = { ...token('a'), session_id: 'conv-1' } as CoreEvent;
		expect(isJobTurnEvent(chat)).toBe(false);
	});

	it('leaves progress events to the runner', () => {
		const ev: CoreEvent = { type: 'jobProgress', job_id: 7, run_id: 42, status: 'running' };
		expect(isJobTurnEvent(ev)).toBe(false);
	});
});

describe('JobTurnText', () => {
	it("gathers a turn's tokens into the text the step shows", () => {
		const t = new JobTurnText();
		expect(t.apply(token('Listing '))).toEqual({ runId: 42, text: 'Listing ' });
		expect(t.apply(token('the images'))).toEqual({ runId: 42, text: 'Listing the images' });
		expect(t.text(42)).toBe('Listing the images');
	});

	it('starts afresh with each model call, keeping the old text until a token comes', () => {
		const t = new JobTurnText();
		t.apply(token('First call'));
		expect(t.apply(round())).toBeNull();
		expect(t.text(42)).toBe('First call');
		expect(t.apply(token('Second'))).toEqual({ runId: 42, text: 'Second' });
	});

	it('follows one turn at a time', () => {
		const t = new JobTurnText();
		t.apply(token('one', 'a'));
		expect(t.apply(token('two', 'b'))).toBeNull();
		expect(t.apply(round('b'))).toBeNull();
		t.apply(done('a'));
		expect(t.apply(token('two', 'b'))).toEqual({ runId: 42, text: 'two' });
	});

	it('moves to the next turn once the last one ended', () => {
		const t = new JobTurnText();
		t.apply(token('spec', 'job-7-run-42-spec-derive-0'));
		t.apply(done('job-7-run-42-spec-derive-0'));
		expect(t.apply(token('retry', 'job-7-run-42-spec-derive-1'))).toEqual({
			runId: 42,
			text: 'retry'
		});
	});

	it("drops the text when a progress line replaces it, and shows the turn's next token alone", () => {
		const t = new JobTurnText();
		t.apply(token('Reading the project'));
		t.clear(42);
		expect(t.text(42)).toBe('');
		expect(t.apply(token('More'))).toEqual({ runId: 42, text: 'More' });
	});

	it('skips empty tokens', () => {
		expect(new JobTurnText().apply(token(''))).toBeNull();
	});

	it('forgets a run', () => {
		const t = new JobTurnText();
		t.apply(token('x'));
		t.forget(42);
		expect(t.text(42)).toBeNull();
	});
});
