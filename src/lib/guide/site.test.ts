import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { GROUPS, parsePage, readPages, renderGuide } from '../../../scripts/build-guide.mjs';

/** The website's copy of the guide, as scripts/build-guide.mjs renders it. */
describe('the guide on the website', () => {
	it('renders every page in docs/guide, and the contents at /guide/', () => {
		const pages = readPages(join(process.cwd(), 'docs/guide'));
		expect(GROUPS.flatMap((g) => g.pages).sort()).toEqual(pages.map((p) => p.name).sort());
		const files = renderGuide(pages);
		expect(files.size).toBe(pages.length + 1);
		expect(files.get('index.html')).toContain('<title>Haruspex user guide</title>');
		expect(files.get('getting-started/index.html')).toContain(
			'<title>Getting started · Haruspex guide</title>'
		);
		expect(files.get('skills/index.html')).toContain(
			'<a href="../job-types/"><code>job-types</code></a> page'
		);
	});

	const sections = (n: number) =>
		Array.from({ length: n }, (_, i) => `## Part \`${i + 1}\` & co\n\nText.\n`).join('\n');
	const page = (name: string, title: string, body = '') =>
		parsePage(
			name,
			`---\ntitle: ${title}\ndescription: About "${name}".\n---\n# ${title}\n\n${body}`
		);
	// Part of a guide, so rendered as an older release's, which may lack pages.
	const pages = [
		page('getting-started', 'Start', '- `chat` — the chat page.\n'),
		page('home', 'Home'),
		page('chat', 'B & co', 'See the `getting-started` page.\n\n| K | V |\n|---|---|\n| a | b |\n')
	];
	const released = true;

	it('links page names, and escapes the head', () => {
		const files = renderGuide(pages, { released });
		const start = files.get('getting-started/index.html')!;
		expect(start).toContain('<li><a href="../chat/"><code>chat</code></a>');
		const chat = files.get('chat/index.html')!;
		expect(chat).toContain('<a href="../getting-started/"><code>getting-started</code></a> page');
		expect(chat).toContain('<link rel="stylesheet" href="../../style.css" />');
		expect(chat).toContain('<title>B &amp; co · Haruspex guide</title>');
		expect(chat).toContain('content="About &quot;chat&quot;."');
		expect(chat).toContain('<table>');
	});

	it('opens only the group a page is in, and marks the page', () => {
		const chat = renderGuide(pages, { released }).get('chat/index.html')!;
		expect(chat.match(/<details class="guide-group" open>/g)).toHaveLength(1);
		expect(chat).toMatch(/<details class="guide-group" open>\s*<summary>Chat and voice</);
		expect(chat).toContain('<a href="../chat/" aria-current="page">B &amp; co</a>');
		expect(chat).toContain('<a href="../#chat-and-voice">Chat and voice</a>');
	});

	it('links the pages before and after a page in its group', () => {
		const files = renderGuide(pages, { released });
		const home = files.get('home/index.html')!;
		expect(home).toContain('rel="prev" href="../getting-started/"');
		expect(home).not.toContain('rel="next"');
		expect(files.get('chat/index.html')).not.toContain('guide-neighbours');
	});

	it('gives the contents a card for each group, folding a long one', () => {
		const start = GROUPS[0].pages.map((name) => page(name, `T ${name}`));
		const root = renderGuide([...start, page('chat', 'Chat')], { released }).get('index.html')!;
		expect(root).toContain('<link rel="stylesheet" href="../style.css" />');
		expect(root.match(/<section class="guide-group"/g)).toHaveLength(2);
		expect(root).toContain(`<summary>${start.length - 3} more</summary>`);
		for (const p of start) expect(root).toContain(`<a href="${p.name}/">${p.title}</a>`);
	});

	it('lists the sections of a page that has many', () => {
		const files = renderGuide(
			[page('home', 'Home', sections(4)), page('chat', 'Chat', `Intro.\n\n${sections(5)}`)],
			{ released }
		);
		expect(files.get('home/index.html')).not.toContain('on-this-page');
		expect(files.get('home/index.html')).toContain('<h2 id="part-4-co">');
		const chat = files.get('chat/index.html')!;
		expect(chat).toContain('<li><a href="#part-5-co">Part <code>5</code> &amp; co</a></li>');
		expect(chat).toMatch(/<p>Intro\.<\/p>\s*<nav class="on-this-page"[\s\S]*<h2 id="part-1-co">/);
	});

	it('gives two sections with one name different ids', () => {
		const home = page('home', 'Home', '## Turn it on\n\n## Turn it on\n');
		const html = renderGuide([home], { released }).get('home/index.html')!;
		expect(html).toContain('<h2 id="turn-it-on">');
		expect(html).toContain('<h2 id="turn-it-on-2">');
	});

	it('renders the next release one folder down, with a line linking back', () => {
		const files = renderGuide(pages, {
			released,
			depth: 1,
			version: { note: 'Unreleased.', link: 'Back to 0.2.28', other: '', noindex: true }
		});
		const chat = files.get('chat/index.html')!;
		expect(chat).toContain('<link rel="stylesheet" href="../../../style.css" />');
		expect(chat).toContain('<a href="../../showcase/">Things you can do</a>');
		expect(chat).toContain('<meta name="robots" content="noindex" />');
		expect(chat).toContain(
			'<p class="version-note">Unreleased. <a href="../../../guide/">Back to 0.2.28</a></p>'
		);
		const latest = renderGuide(pages, {
			released,
			version: { note: 'For 0.2.28.', link: 'Next release', other: 'next/' }
		}).get('index.html')!;
		expect(latest).toContain('<a href="../next/guide/">Next release</a>');
		expect(latest).not.toContain('noindex');
	});

	it('fails on a page in no group, or puts an older release\'s under "More"', () => {
		const all = readPages(join(process.cwd(), 'docs/guide'));
		const extra = [...all, page('gone', 'Gone')];
		expect(() => renderGuide(extra)).toThrow('gone: not listed in GROUPS');
		expect(() => renderGuide(all.slice(1))).toThrow(`GROUPS: no page "${all[0].name}"`);
		const files = renderGuide(extra, { released });
		expect(files.get('index.html')).toContain('<h2>More</h2>');
		expect(files.has('gone/index.html')).toBe(true);
	});

	it('fails on a link to a page that does not exist', () => {
		const broken = parsePage('getting-started', '# S\n\nSee the `nowhere` page.\n');
		expect(() => renderGuide([broken], { released })).toThrow('no page "nowhere"');
	});
});
