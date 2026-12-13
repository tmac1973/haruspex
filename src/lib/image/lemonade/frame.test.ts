import { describe, it, expect } from 'vitest';
import { editWindow, windowSize } from './frame';

/** A `width`×`height` mask, white over the box. */
function mask(width: number, height: number, [l, t, r, b]: number[]): Uint8Array {
	const out = new Uint8Array(width * height);
	for (let y = t; y < b; y++) for (let x = l; x < r; x++) out[y * width + x] = 255;
	return out;
}

describe('editWindow', () => {
	it('is the mask’s box grown by half on each side, inside the picture', () => {
		// 300 wide grows 150 a side (clamped at 1000); 200 tall grows 100. As in core's test.
		expect(editWindow(mask(1000, 800, [600, 400, 900, 600]), 1000, 800)).toEqual({
			x: 450,
			y: 300,
			width: 550,
			height: 400
		});
	});

	it('keeps at least 32 px around a small area', () => {
		expect(editWindow(mask(500, 500, [250, 250, 251, 251]), 500, 500)).toEqual({
			x: 218,
			y: 218,
			width: 65,
			height: 65
		});
	});

	it('is null when the mask lets nothing change', () => {
		expect(editWindow(new Uint8Array(100), 10, 10)).toBeNull();
	});
});

describe('windowSize', () => {
	it('asks for the window’s shape at the whole picture’s pixel count, in sixteens', () => {
		const [w, h] = windowSize({ x: 0, y: 0, width: 574, height: 523 }, [1024, 1024]);
		expect([w % 16, h % 16]).toEqual([0, 0]);
		expect(w).toBeGreaterThan(h);
		expect((w * h) / (1024 * 1024)).toBeGreaterThan(0.95);
		expect((w * h) / (1024 * 1024)).toBeLessThan(1.05);
	});
});
