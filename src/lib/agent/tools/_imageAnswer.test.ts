import { describe, it, expect } from 'vitest';
import { imageAnswerText, savedLineOf } from './_imageAnswer';

const drawn = {
	verb: 'Image ready',
	width: 1024,
	height: 768,
	model: 'openai/gpt-image-2',
	seed: 7,
	markdown: '![a fox](haruspex-image:abc)',
	sees: false,
	saved: null,
	notes: []
};

describe('imageAnswerText', () => {
	it('names the backend and the price when a paid backend made it', () => {
		expect(imageAnswerText({ ...drawn, servedBy: 'OpenRouter', costUsd: 0.04 })).toMatch(
			/^Image ready \(1024×768, openai\/gpt-image-2, seed 7, backend: OpenRouter, cost \$0\.04\)\./
		);
	});

	it('says nothing of cost when there was none', () => {
		expect(imageAnswerText({ ...drawn, servedBy: 'ComfyUI at gpu:8188' })).not.toContain('cost');
	});
});

describe('savedLineOf', () => {
	it('names the file written', () => {
		expect(savedLineOf({ path: 'sun.png' }, null)).toBe('Wrote sun.png.');
	});

	it('says the user kept both, so the model leaves the old file alone', () => {
		expect(savedLineOf({ path: 'sun-3.png', keptBoth: 'sun.png' }, null)).toBe(
			'Wrote sun-3.png. sun.png already existed and the user chose Keep both, so this was ' +
				"written as sun-3.png. Leave sun.png as it is: don't copy or move the new file onto it."
		);
	});

	it('says why nothing was written', () => {
		expect(savedLineOf({ path: 'sun.png' }, 'Could not write sun.png: disk full')).toBe(
			'It is in the chat, but Could not write sun.png: disk full'
		);
	});
});
