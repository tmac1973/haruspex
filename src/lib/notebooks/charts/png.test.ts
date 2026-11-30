import { afterEach, describe, expect, it, vi } from 'vitest';
import { svgToPng } from './png';

afterEach(() => vi.restoreAllMocks());

describe('svgToPng', () => {
	it('draws the SVG at twice its size on white', async () => {
		const drawImage = vi.fn();
		const fillRect = vi.fn();
		vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue({
			drawImage,
			fillRect,
			fillStyle: ''
		} as unknown as CanvasRenderingContext2D);
		vi.spyOn(HTMLCanvasElement.prototype, 'toDataURL').mockReturnValue('data:image/png;base64,AA');
		let src = '';
		vi.stubGlobal(
			'Image',
			class {
				onload: (() => void) | null = null;
				onerror: (() => void) | null = null;
				set src(v: string) {
					src = v;
					queueMicrotask(() => this.onload?.());
				}
			}
		);
		const url = await svgToPng('<svg/>', 100, 50);
		expect(url).toBe('data:image/png;base64,AA');
		expect(src).toMatch(/^data:image\/svg\+xml;charset=utf-8,/);
		expect(drawImage).toHaveBeenCalledWith(expect.anything(), 0, 0, 200, 100);
		vi.unstubAllGlobals();
	});

	it('gives up on an image that never loads', async () => {
		vi.useFakeTimers();
		vi.stubGlobal('Image', class {});
		const p = svgToPng('<svg/>', 10, 10);
		vi.advanceTimersByTime(5000);
		await expect(p).rejects.toThrow(/could not be drawn/);
		vi.useRealTimers();
		vi.unstubAllGlobals();
	});
});
