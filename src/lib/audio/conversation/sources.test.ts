import { describe, expect, it } from 'vitest';
import { isOnlyLinks, isSourcesLabel, startsSources } from './sources';

describe('startsSources', () => {
	it.each([
		'Sources: [NASA](https://nasa.gov) and [ESA](https://esa.int).',
		'Source: Apple’s own data sheet.',
		'**Sources:** [NASA](https://nasa.gov)',
		'**Sources**: [NASA](https://nasa.gov)',
		'**Sources**\n[NASA](https://nasa.gov)',
		'*(Source: [NASA](https://nasa.gov))*',
		' Source for the first column: [Apple](https://apple.com).',
		'Sources used here: https://nasa.gov',
		'References: [1] NASA',
		'Quellen: [NASA](https://nasa.gov)',
		'Quelle: NASA',
		'Références : NASA',
		'Fuentes: [NASA](https://nasa.gov)',
		'Fonti: NASA',
		'Fontes: NASA',
		'Bronnen: NASA',
		'Źródła: NASA',
		'Πηγές: NASA',
		'Nguồn tham khảo: NASA',
		'المصادر: NASA',
		'资料来源：NASA',
		'出典：NASA',
		'참고 자료: NASA'
	])('finds them in %j', (text) => expect(startsSources(text)).toBe(true));

	it.each([
		'Sources say that it rains: take a coat.',
		'Source code: it is in the main folder.',
		'Sources of iron are lentils and spinach.',
		'The sources: [NASA](https://nasa.gov).',
		'Sources',
		'Resources: 4 GB of memory.',
		'My pick: [the Air](https://apple.com).'
	])('leaves %j', (text) => expect(startsSources(text)).toBe(false));
});

describe('isSourcesLabel', () => {
	it('takes only the label', () => {
		expect(['Sources.', 'Quellen', '出典', 'Further reading:'].every(isSourcesLabel)).toBe(true);
		expect(['Sources of iron.', 'Energy sources.', ''].some(isSourcesLabel)).toBe(false);
	});
});

describe('isOnlyLinks', () => {
	it.each([
		'[NASA](https://nasa.gov), [ESA](https://esa.int).',
		'[A (b)](https://a.org/x_(y)) · [C](https://c.org "C, d")',
		'([Apple](https://apple.com))',
		'([Apple](https://apple.com)).',
		'https://nasa.gov | https://esa.int'
	])('is true of %j', (text) => expect(isOnlyLinks(text)).toBe(true));

	it.each([
		'[The Air](https://apple.com)',
		'[The Air](https://apple.com).',
		'[The Air](https://apple.com) beats [the XPS](https://dell.com).',
		'Read [the guide](https://a.org), [the notes](https://b.org).',
		'It is light ([Apple](https://apple.com)).',
		'()',
		''
	])('is false of %j', (text) => expect(isOnlyLinks(text)).toBe(false));
});
