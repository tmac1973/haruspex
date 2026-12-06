import { describe, expect, it } from 'vitest';
import { stripPhrase } from './body';

describe('stripPhrase', () => {
	it('strips the phrase and Re: from a subject', () => {
		expect(stripPhrase('Re: ask haruspex: e-bikes', 'ask haruspex')).toBe('e-bikes');
		expect(stripPhrase('Best e-bikes — ASK HARUSPEX', 'ask haruspex')).toBe('Best e-bikes');
		expect(stripPhrase('ask haruspex', 'ask haruspex')).toBe('');
	});
});
