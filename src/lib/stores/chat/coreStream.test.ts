import { describe, expect, it } from 'vitest';
import { CoreTurnStream } from './coreStream';

describe('CoreTurnStream', () => {
	it('keeps the whole turn, and the model call in flight on its own', () => {
		const s = new CoreTurnStream();
		s.text('Reading the file.');
		s.newRound();
		s.text('Done.');
		expect(s.fullText).toBe('Reading the file.Done.');
		expect(s.round).toEqual({ display: 'Done.', text: 'Done.', reasoning: '' });
	});

	it("wraps each round's reasoning in its own think block", () => {
		const s = new CoreTurnStream();
		s.reasoning('plan one');
		s.text('First.');
		s.newRound();
		s.reasoning('plan two');
		s.text('Second.');
		// The turn's display keeps the second round's reasoning out of its text.
		expect(s.display).toBe('<think>plan one</think>\n\nFirst.<think>plan two</think>\n\nSecond.');
		expect(s.round.display).toBe('<think>plan two</think>\n\nSecond.');
		expect(s.round.reasoning).toBe('plan two');
		expect(s.round.text).toBe('Second.');
	});

	it('starts a round empty', () => {
		const s = new CoreTurnStream();
		s.text('x');
		s.newRound();
		expect(s.round).toEqual({ display: '', text: '', reasoning: '' });
	});
});
