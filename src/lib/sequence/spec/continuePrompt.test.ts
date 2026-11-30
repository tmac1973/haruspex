import { describe, it, expect } from 'vitest';
import { continuationPrompt, guessHeld, hasQuotedSpeech, withoutSpeech } from './continuePrompt';

const SAYS =
	'A man in a yellow jacket walks along a park path. He says: "I left the keys near the fountain." The camera is static.';

describe('withoutSpeech', () => {
	it('drops the sentences that quote speech and keeps the rest', () => {
		expect(withoutSpeech(SAYS)).toBe(
			'A man in a yellow jacket walks along a park path. The camera is static.'
		);
		expect(withoutSpeech('She whispers “come here” softly. A dog barks.')).toBe('A dog barks.');
		expect(withoutSpeech('He says: "Hi!" Then he leaves.')).toBe('Then he leaves.');
		expect(withoutSpeech('A fox walks in snow.')).toBe('A fox walks in snow.');
	});
});

describe('guessHeld', () => {
	it('calls a silent clip, or one whose prompt quotes nothing, silent', () => {
		expect(guessHeld({ prompt: SAYS, hasAudio: false })).toEqual({ kind: 'silent' });
		expect(guessHeld({ prompt: 'A fox walks.', hasAudio: true })).toEqual({ kind: 'silent' });
		expect(guessHeld({ prompt: SAYS, hasAudio: true })).toEqual({ kind: 'unknown' });
	});
});

describe('continuationPrompt', () => {
	it('carries the scene on, without saying the section’s line again', () => {
		const p = continuationPrompt(SAYS, { kind: 'silent' });
		expect(p.startsWith('The shot carries on without a cut.')).toBe(true);
		expect(hasQuotedSpeech(p)).toBe(false);
		expect(p).toContain('walks along a park path');
		expect(p.endsWith('No more words are spoken.')).toBe(true);
	});

	it('starts the line with exactly the held words when they are known', () => {
		const p = continuationPrompt(SAYS, { kind: 'words', text: '…near the fountain.' });
		expect(p).toContain('The speaker finishes the line: "…near the fountain."');
		expect(p).not.toContain('I left the keys');
	});

	it('finishes the sentence without quoting it when the held words are unknown', () => {
		const p = continuationPrompt(SAYS, { kind: 'unknown' });
		expect(p).toContain('finishes the sentence already under way');
		expect(hasQuotedSpeech(p)).toBe(false);
	});

	it('says nothing about speech for a scene without any', () => {
		expect(continuationPrompt('A fox walks in snow.', { kind: 'silent' })).toBe(
			'The shot carries on without a cut. A fox walks in snow.'
		);
	});
});
