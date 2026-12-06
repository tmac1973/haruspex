import { describe, expect, it } from 'vitest';
import { autosizeTextarea, onlyInserted } from './autosize.ts';

function textarea(style: string, scrollHeight: number, clientHeight = 0): HTMLTextAreaElement {
	const el = document.createElement('textarea');
	el.setAttribute('style', style);
	const size = { scrollHeight, clientHeight };
	Object.defineProperty(el, 'scrollHeight', { get: () => size.scrollHeight });
	Object.defineProperty(el, 'clientHeight', { get: () => size.clientHeight });
	Object.assign(el, { size });
	document.body.append(el);
	return el;
}

function sizeOf(el: HTMLTextAreaElement): { scrollHeight: number; clientHeight: number } {
	return (el as unknown as { size: { scrollHeight: number; clientHeight: number } }).size;
}

describe('autosizeTextarea', () => {
	it('sets a content-box textarea to its text height, without the padding', () => {
		const el = textarea('padding: 8px 10px; border: 1px solid', 54);
		autosizeTextarea(el);
		expect(el.style.height).toBe('38px');
	});

	it('adds the borders for a border-box textarea', () => {
		const el = textarea('box-sizing: border-box; padding: 8px; border: 1px solid', 54);
		autosizeTextarea(el);
		expect(el.style.height).toBe('56px');
	});
});

describe('autosizeTextarea parent', () => {
	it('leaves the parent as it found it', () => {
		const parent = document.createElement('div');
		parent.style.minHeight = '10px';
		const el = textarea('padding: 0', 20);
		parent.append(el);
		autosizeTextarea(el);
		expect(parent.style.minHeight).toBe('10px');
		expect(el.style.height).toBe('20px');
	});
});

describe('autosizeTextarea while typing', () => {
	/** A textarea already fitted once, with its parent watched for the hold. */
	function fittedOnce() {
		const parent = document.createElement('div');
		const el = textarea('padding: 0', 20, 20);
		parent.append(el);
		el.value = 'hello';
		autosizeTextarea(el);
		let held = 0;
		const style = parent.style;
		Object.defineProperty(style, 'minHeight', {
			get: () => '',
			set: () => {
				held++;
			}
		});
		return { el, held: () => held };
	}

	it('measures nothing more when typed text still fits', () => {
		const { el, held } = fittedOnce();
		el.value = 'hello world';
		autosizeTextarea(el);
		expect(el.style.height).toBe('20px');
		expect(held()).toBe(0);
	});

	it('grows without the shrink-and-measure when typed text overflows', () => {
		const { el, held } = fittedOnce();
		sizeOf(el).scrollHeight = 40;
		el.value = 'hello\nworld';
		autosizeTextarea(el);
		expect(el.style.height).toBe('40px');
		expect(held()).toBe(0);
	});

	it('measures afresh after a deletion, so the box can shrink', () => {
		const { el, held } = fittedOnce();
		sizeOf(el).scrollHeight = 18;
		el.value = 'hell';
		autosizeTextarea(el);
		expect(el.style.height).toBe('18px');
		expect(held()).toBeGreaterThan(0);
	});
});

describe('onlyInserted', () => {
	it('is true for text typed at the end, start or middle', () => {
		expect(onlyInserted('abc', 'abcd')).toBe(true);
		expect(onlyInserted('abc', 'xabc')).toBe(true);
		expect(onlyInserted('abc', 'abXYc')).toBe(true);
		expect(onlyInserted('', 'a')).toBe(true);
	});

	it('is false when anything was taken out or replaced', () => {
		expect(onlyInserted('abc', 'ab')).toBe(false);
		expect(onlyInserted('abc', 'abc')).toBe(false);
		expect(onlyInserted('a\nb', 'axyz')).toBe(false);
		expect(onlyInserted('abc', '')).toBe(false);
	});
});
