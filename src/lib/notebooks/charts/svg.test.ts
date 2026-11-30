import { describe, it, expect } from 'vitest';
import { sceneToSvg } from './svg';

describe('sceneToSvg', () => {
	const svg = sceneToSvg(
		{
			width: 100,
			height: 50,
			tips: ['a'],
			marks: [
				{ kind: 'text', x: 1, y: 2, text: '<b>&"\'', fill: '#000' },
				{ kind: 'rect', x: 0, y: 0, width: 5, height: 5, fill: '#f00', tip: 0 },
				{ kind: 'path', d: 'M0,0L1,1', fill: '#0f0', at: { x: 10, y: 20 } }
			]
		},
		'Spend "by" month'
	);

	it('escapes text and attributes', () => {
		expect(svg).toContain('&lt;b&gt;&amp;&quot;&#39;');
		expect(svg).toContain('aria-label="Spend &quot;by&quot; month"');
		expect(svg).not.toContain('<b>');
	});

	it('parses as SVG', () => {
		const doc = new DOMParser().parseFromString(svg, 'image/svg+xml');
		expect(doc.querySelector('parsererror')).toBeNull();
		expect(doc.documentElement.getAttribute('viewBox')).toBe('0 0 100 50');
	});

	it('marks hover targets with their tip', () => {
		expect(svg).toMatch(/<rect[^>]*data-tip="0"/);
		expect(svg).toContain('transform="translate(10 20)"');
	});
});
