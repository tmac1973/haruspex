import { afterEach, describe, expect, it } from 'vitest';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { __emitCoreEventForTest as emit } from '#lib/stores/coreEventBridge.svelte.ts';
import { SpeechFeed } from './speechFeed';
import { turnEvents, type TurnEventHandlers } from './turnEvents';

let stop: (() => void) | null = null;
afterEach(() => {
	stop?.();
	stop = null;
});

/** Follow `sessionId`, and keep each event as a line. */
function follow(sessionId: () => string, extra: Partial<TurnEventHandlers> = {}): string[] {
	const log: string[] = [];
	stop = turnEvents(sessionId, {
		text: (delta) => log.push(`text ${delta}`),
		round: () => log.push('round'),
		step: (step) => log.push(`step ${step.toolName} ${step.status} ${step.label}`),
		steered: (count) => log.push(`steered ${count}`),
		missed: () => log.push('missed'),
		done: (reason) => log.push(`done ${reason}`),
		failed: ({ cancelled, message }) => log.push(`failed ${cancelled} ${message}`),
		...extra
	});
	return log;
}

/** The events of one turn. */
function turn(session: string, id = 't1') {
	const at = { session_id: session, turn_id: id };
	return {
		text: (delta: string, provisional = false): CoreEvent => ({
			type: 'tokenDelta',
			...at,
			delta,
			provisional
		}),
		round: (round: number): CoreEvent => ({ type: 'toolRoundStart', ...at, round }),
		step: (status: string): CoreEvent => ({
			type: 'toolStep',
			...at,
			step_id: 's1',
			tool_name: 'web_search',
			status,
			label: 'weather in Halifax'
		}),
		steered: (count: number): CoreEvent => ({ type: 'steeringTaken', ...at, count }),
		done: (stop_reason: string | null = null): CoreEvent => ({
			type: 'turnComplete',
			...at,
			stop_reason
		}),
		failed: (cancelled: boolean): CoreEvent => ({
			type: 'turnError',
			...at,
			message: 'It broke.',
			cancelled
		})
	};
}

describe('turnEvents', () => {
	it('tells a turn from its first word to its end', () => {
		const log = follow(() => 'c1');
		const t = turn('c1');
		for (const event of [
			t.round(1),
			t.text('Let me '),
			t.text('look.'),
			t.step('running'),
			t.step('done'),
			t.steered(2),
			t.round(2),
			t.text('Sunny.'),
			t.done()
		]) {
			emit(event);
		}
		expect(log).toEqual([
			'round',
			'text Let me ',
			'text look.',
			'round',
			'step web_search running weather in Halifax',
			'step web_search done weather in Halifax',
			'steered 2',
			'round',
			'text Sunny.',
			'done null'
		]);
	});

	it('says why a turn ended', () => {
		const log = follow(() => 'c1');
		emit(turn('c1', 't1').done('max_iterations'));
		emit(turn('c1', 't2').failed(false));
		emit(turn('c1', 't3').failed(true));
		expect(log).toEqual(['done max_iterations', 'failed false It broke.', 'failed true It broke.']);
	});

	it('leaves out provisional text and reasoning', () => {
		const log = follow(() => 'c1');
		emit(turn('c1').text('Not the answer.', true));
		emit({ type: 'reasoningDelta', session_id: 'c1', turn_id: 't1', delta: 'Hmm.' });
		expect(log).toEqual([]);
	});

	it('ignores the events of another session', () => {
		const log = follow(() => 'c1');
		const other = turn('c2');
		for (const event of [
			other.round(1),
			other.text('No.'),
			other.step('running'),
			other.steered(1),
			other.done(),
			other.failed(true)
		]) {
			emit(event);
		}
		expect(log).toEqual([]);
	});

	it('follows a Shell tab whose id changes as its terminal starts', () => {
		let id = 'shell-main';
		const log = follow(() => id);
		emit(turn('shell-main', 't1').text('Before.'));
		id = '42';
		emit(turn('shell-main', 't1').text('Late.'));
		emit(turn('42', 't2').text('After.'));
		expect(log).toEqual(['text Before.', 'text After.']);
	});

	it('gives one missed for a resync', () => {
		const log = follow(() => 'c1');
		emit({ type: 'resyncRequired', last_seq: 9 });
		expect(log).toEqual(['missed']);
	});

	it('leaves out a stopped turn that ends after the next has started', () => {
		const log = follow(() => 'c1');
		emit(turn('c1', 't1').text('Old.'));
		emit(turn('c1', 't2').text('New.'));
		emit(turn('c1', 't1').failed(true));
		emit(turn('c1', 't2').text(' More.'));
		expect(log).toEqual(['text Old.', 'text New.', 'text  More.']);
	});

	it('keeps to the new turn when a stopped one that was never heard ends', () => {
		// A typed turn sat in a slow tool when the conversation began.
		const log = follow(() => 'c1');
		emit(turn('c1', 'new').round(1));
		emit(turn('c1', 'new').text('New.'));
		emit(turn('c1', 'old').step('done'));
		emit(turn('c1', 'old').failed(true));
		emit(turn('c1', 'new').text(' More.'));
		emit(turn('c1', 'new').done());
		expect(log).toEqual(['round', 'text New.', 'text  More.', 'done null']);
	});

	it('keeps to the new turn when its text is the first that is heard of it', () => {
		const log = follow(() => 'c1');
		emit(turn('c1', 'new').text('New.'));
		emit(turn('c1', 'old').failed(true));
		emit(turn('c1', 'new').text(' More.'));
		expect(log).toEqual(['text New.', 'text  More.']);
	});

	it('hears the new turn when the stopped one ends before it', () => {
		const log = follow(() => 'c1');
		emit(turn('c1', 'old').step('done'));
		emit(turn('c1', 'old').failed(true));
		emit(turn('c1', 'new').step('done'));
		emit(turn('c1', 'new').round(1));
		emit(turn('c1', 'new').text('New.'));
		expect(log).toEqual([
			'step web_search done weather in Halifax',
			'failed true It broke.',
			'step web_search done weather in Halifax',
			'round',
			'text New.'
		]);
	});

	it('hears the end of a turn that never came to a model call', () => {
		const log = follow(() => 'c1');
		emit(turn('c1', 't1').text('One.'));
		emit(turn('c1', 't1').done());
		emit(turn('c1', 't2').failed(true));
		expect(log).toEqual(['text One.', 'done null', 'failed true It broke.']);
	});

	it.each([
		['text', (t: ReturnType<typeof turn>) => t.text('New.'), 'text New.'],
		['its end', (t: ReturnType<typeof turn>) => t.done(), 'done null']
	])('hears a turn that began while events were lost, from %s on', (_, event, line) => {
		const log = follow(() => 'c1');
		emit(turn('c1', 'old').text('Old.'));
		// The end of the old turn and the start of the new one are lost here.
		emit({ type: 'resyncRequired', last_seq: 9 });
		emit(event(turn('c1', 'new')));
		expect(log).toEqual(['text Old.', 'missed', line]);
	});

	it('keeps to the new turn when an old one ends after events were lost', () => {
		const log = follow(() => 'c1');
		emit(turn('c1', 'old').text('Old.'));
		emit({ type: 'resyncRequired', last_seq: 9 });
		emit(turn('c1', 'old').step('progress'));
		emit(turn('c1', 'new').text('New.'));
		emit(turn('c1', 'old').failed(true));
		emit(turn('c1', 'new').text(' More.'));
		expect(log).toEqual([
			'text Old.',
			'missed',
			'step web_search progress weather in Halifax',
			'text New.',
			'text  More.'
		]);
	});

	it('hears the end of a turn under a new id when the one before never ended', () => {
		let id = 'shell-main';
		const log = follow(() => id);
		emit(turn('shell-main', 't1').text('Before.'));
		id = '42';
		emit(turn('42', 't2').failed(false));
		expect(log).toEqual(['text Before.', 'failed false It broke.']);
	});

	it('ends no sentence for a step that only reports progress', () => {
		const log = follow(() => 'c1');
		const t = turn('c1');
		emit(t.text('Half a '));
		emit(t.step('progress'));
		emit(t.text('sentence.'));
		expect(log).not.toContain('round');
	});

	it('hears nothing once stopped', () => {
		const log = follow(() => 'c1');
		stop?.();
		emit(turn('c1').text('Hello.'));
		emit({ type: 'resyncRequired', last_seq: 9 });
		expect(log).toEqual([]);
	});

	it('has text before a tool call spoken as the tool starts, even with no full stop', () => {
		const said: string[] = [];
		const feed = new SpeechFeed({ read: 'opening', onSentence: (text) => said.push(text) });
		follow(() => 'c1', {
			text: (delta) => feed.push(delta),
			round: () => feed.roundEnd(),
			done: () => feed.finish()
		});
		const t = turn('c1');
		emit(t.round(1));
		emit(t.text('Let me check the weather'));
		expect(said).toEqual([]);
		emit(t.step('running'));
		expect(said).toEqual(['Let me check the weather.']);
		emit(t.step('done'));
		emit(t.round(2));
		emit(t.text('It will be sunny on Saturday.'));
		emit(t.done());
		expect(said).toEqual(['Let me check the weather.', 'It will be sunny on Saturday.']);
	});
});
