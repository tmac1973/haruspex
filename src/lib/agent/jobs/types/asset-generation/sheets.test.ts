import { describe, it, expect } from 'vitest';
import { gridFor, sheetPrompt, sheetRequest, SHEET_EDGE } from './sheets';
import type { AssetSpec } from '#lib/assets/spec/types.ts';
import { makeEntry as entry, makeSpec } from './_fixtures';

function spec(over: Partial<AssetSpec> = {}): AssetSpec {
	return makeSpec({
		style: { prompt: '16-bit pixel art, bold outlines.', negativePrompt: 'photo' },
		anchor: { image: 'a.png', recipe: 'a.json' },
		normalize: {} as AssetSpec['normalize'],
		...over
	});
}

describe('gridFor', () => {
	it('is as square as possible, rows filled first', () => {
		expect(gridFor(1)).toEqual({ cols: 1, rows: 1 });
		expect(gridFor(2)).toEqual({ cols: 2, rows: 1 });
		expect(gridFor(4)).toEqual({ cols: 2, rows: 2 });
		expect(gridFor(5)).toEqual({ cols: 3, rows: 2 });
		expect(gridFor(9)).toEqual({ cols: 3, rows: 3 });
	});
});

describe('sheetPrompt', () => {
	it('spells out every position, row by row, after the style', () => {
		const p = sheetPrompt(
			['sword', 'potion', 'coin', 'wrench'].map((id) => entry(id)),
			'16-bit pixel art.'
		);
		expect(p).toMatch(
			/^16-bit pixel art\. A sprite sheet of four separate game sprites in a two by two grid/
		);
		expect(p).toContain('Row 1, left to right: a sword; a potion.');
		expect(p).toContain('Row 2, left to right: a coin; a wrench.');
	});

	it('says one row as one row, not as a grid', () => {
		// "a two by one grid" came back as two by two, with an extra subject.
		const p = sheetPrompt([entry('sword'), entry('potion')], 'pixel art');
		expect(p).toContain('two separate game sprites side by side in a single row');
		expect(p).not.toContain('grid');
	});

	it('asks for one subject as a single centred sprite, not a sheet of one', () => {
		const p = sheetPrompt([entry('sword')], 'pixel art');
		expect(p).toContain('A single game sprite of a sword.');
		expect(p).not.toMatch(/sheet|grid/);
	});
});

describe('sheetRequest', () => {
	it('asks for transparency at the sheet edge, with the seed left to the backend', () => {
		const r = sheetRequest(
			[entry('sword'), entry('potion')],
			spec({ style: { prompt: 'x', model: 'ming.safetensors' } })
		);
		expect(r).toMatchObject({
			transparent: true,
			width: SHEET_EDGE,
			height: SHEET_EDGE,
			seed: null,
			model: 'ming.safetensors'
		});
	});
});
