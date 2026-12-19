import { describe, it, expect } from 'vitest';
import { musicCapabilityLine } from './capabilityLine';

describe('musicCapabilityLine', () => {
	it('says what each model does, its score covers and its longest song', () => {
		expect(musicCapabilityLine({ tasks: ['text2music'], uploads: false }).text).toBe(
			'new songs only'
		);
		expect(
			musicCapabilityLine({
				tasks: ['text2music', 'cover', 'retake'],
				uploads: false,
				score: true,
				maxSeconds: 600
			}).text
		).toBe('new songs, covers from a score, retakes, up to 10 min');
		expect(
			musicCapabilityLine({ tasks: ['text2music', 'cover', 'repaint'], uploads: true }).text
		).toBe('new songs, restyle, redo and extend, style references');
	});
});
