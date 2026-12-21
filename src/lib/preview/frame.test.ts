import { describe, expect, it } from 'vitest';
import { visibleFrame } from './frame';

const box = (left: number, top: number, right: number, bottom: number) => ({
	left,
	top,
	right,
	bottom
});

describe('visibleFrame', () => {
	it('is the iframe when the stage shows all of it', () => {
		expect(visibleFrame(box(100, 40, 490, 800), box(0, 40, 1100, 800))).toEqual({
			x: 100,
			y: 40,
			width: 390,
			height: 760
		});
	});

	it('clips an iframe wider than its stage', () => {
		expect(visibleFrame(box(-200, 40, 620, 800), box(0, 40, 500, 800))).toEqual({
			x: 0,
			y: 40,
			width: 500,
			height: 760
		});
	});

	it('is empty when the stage shows none of it', () => {
		const r = visibleFrame(box(600, 40, 700, 800), box(0, 40, 500, 800));
		expect(r.width).toBe(0);
	});
});
