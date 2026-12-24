import { describe, expect, it } from 'vitest';
import type { SearchStep } from '#lib/agent/turnTypes.ts';
import type { CoreToolStepUpdate } from '#lib/stores/chat/coreDriver.ts';
import { CoreTurnStream } from '#lib/stores/chat/coreStream.ts';
import { joinTexts, TurnText } from './turnText';

/** A turn, fed to a `TurnText` the way `awaitCoreTurn` feeds the store. */
function turn() {
	const stream = new CoreTurnStream();
	const text = new TurnText();
	const t = {
		text,
		steps: [] as SearchStep[],
		showing: '',
		call() {
			stream.newRound();
			t.showing = text.onRound(stream.round);
		},
		write(delta: string) {
			stream.text(delta);
			t.showing = text.onRound(stream.round);
		},
		think(delta: string) {
			stream.reasoning(delta);
			t.showing = text.onRound(stream.round);
		},
		step(id: string, status = 'running') {
			const step: CoreToolStepUpdate = {
				stepId: id,
				toolName: 'run_command',
				status,
				label: id,
				detail: null
			};
			t.steps = text.place(t.steps, step);
		},
		leads: () => t.steps.map((s) => [s.id, s.lead]),
		answer: () => text.answer(stream.fullText)
	};
	return t;
}

describe('TurnText', () => {
	it('gives each call’s text to the first step after it, and the rest to the answer', () => {
		const t = turn();
		t.call();
		t.write('Reading the log.');
		expect(t.showing).toBe('Reading the log.');
		t.step('a');
		t.step('a', 'done');
		t.step('b');
		t.step('b', 'done');
		t.call();
		expect(t.showing).toBe('');
		t.write('Restarting it.');
		t.step('c');
		t.call();
		t.write('Fixed.');

		expect(t.leads()).toEqual([
			['a', 'Reading the log.'],
			['b', undefined],
			['c', 'Restarting it.']
		]);
		expect(t.showing).toBe('Fixed.');
		expect(t.answer()).toBe('Fixed.');
	});

	it('keeps what a call wrote without running a tool, for the next step', () => {
		// Core asks some answers to go on (a nudge): the turn has text, then more calls.
		const t = turn();
		t.call();
		t.write('It is the port.');
		t.call();
		expect(t.showing).toBe('It is the port.');
		t.write('Checking it.');
		expect(t.showing).toBe('It is the port.\n\nChecking it.');
		t.step('a');
		t.call();
		t.write('Yes.');
		expect(t.steps[0].lead).toBe('It is the port.\n\nChecking it.');
		expect(t.answer()).toBe('Yes.');
		t.call();
		t.write('Port 80.');
		expect(t.answer()).toBe('Yes.\n\nPort 80.');
	});

	it('shows reasoning only while it streams, and leaves it off the step', () => {
		const t = turn();
		t.call();
		t.think('which unit?');
		expect(t.showing).toBe('<think>which unit?');
		t.write('Listing units.');
		t.step('a');
		expect(t.steps[0].lead).toBe('Listing units.');
	});

	it('leaves calls written as text off the step', () => {
		const t = turn();
		t.call();
		t.write('Looking.<tool_call>{"name":"run_command","arguments":{}}</tool_call>');
		expect(t.showing).toBe('Looking.');
		t.step('a');
		expect(t.steps[0].lead).toBe('Looking.');
		expect(t.answer()).toBe('');
	});

	it('loses no text to a step that comes before it', () => {
		const t = turn();
		t.call();
		t.step('recall', 'done');
		t.write('Hello.');
		expect(t.leads()).toEqual([['recall', undefined]]);
		expect(t.showing).toBe('Hello.');
		expect(t.answer()).toBe('Hello.');
	});
});

describe('joinTexts', () => {
	it('leaves out the empty ones', () => {
		expect(joinTexts(['a', ' ', '', 'b'])).toBe('a\n\nb');
		expect(joinTexts([])).toBe('');
	});
});
