import { describe, expect, it } from 'vitest';
import { PAIR_LINK_LIFETIME_MS, forgetLink, keepLink, openLink } from './openLinks.ts';

describe('pairing links kept to show again', () => {
	it('keeps a link until it expires', () => {
		keepLink('d1', 'link-1', null, 1000);
		expect(openLink('d1', null, 1000 + PAIR_LINK_LIFETIME_MS - 1)).toBe('link-1');
		expect(openLink('d1', null, 1000 + PAIR_LINK_LIFETIME_MS)).toBeNull();
		// Expired is forgotten.
		expect(openLink('d1', null, 1000)).toBeNull();
	});

	it('drops a link once its device has been used, since it paired', () => {
		keepLink('d2', 'link-2', 50, 1000);
		expect(openLink('d2', 50, 2000)).toBe('link-2');
		expect(openLink('d2', 3000, 2000)).toBeNull();
		expect(openLink('d2', 50, 2000)).toBeNull();
	});

	it('forgets a link on request, and knows none for another device', () => {
		keepLink('d3', 'link-3', null, 1000);
		expect(openLink('other', null, 1000)).toBeNull();
		forgetLink('d3');
		expect(openLink('d3', null, 1000)).toBeNull();
	});
});
