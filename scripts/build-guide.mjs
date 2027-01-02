#!/usr/bin/env node
// Render the user guide (docs/guide/*.md) as pages of the website, into
// site/guide/: /guide/ is the contents, and every page is /guide/<name>/.
// GROUPS below sorts the pages for the contents and the sidebar.
// Run by .github/workflows/pages.yml before it publishes site/, and by CI to
// catch a page that won't render. The output is gitignored: the Markdown is
// the only source, the same one the app compiles in.
//
// Usage: node scripts/build-guide.mjs [out dir, default site/guide]
//
// The website carries two copies, the released guide and the next one; see
// scripts/build-site.mjs.

import { mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { Marked } from 'marked';

/**
 * The guide's groups, in reading order, and each one's pages. A new page in
 * docs/guide/ has to go in one. They are kept here, not in the pages, so that
 * the released guide, whose Markdown comes from its tag, gets them too.
 * @type {{ title: string, pages: string[] }[]}
 */
export const GROUPS = [
	{
		title: 'Start here',
		pages: [
			'getting-started',
			'home',
			'models',
			'lean-mode',
			'shortcuts',
			'updates',
			'tray',
			'troubleshooting'
		]
	},
	{
		title: 'Chat and voice',
		pages: [
			'chat',
			'chat-conversations',
			'conversation',
			'voice',
			'speech',
			'memory',
			'context',
			'tool-loading'
		]
	},
	{
		title: 'Research and notebooks',
		pages: [
			'search-and-network',
			'notebooks',
			'notebook-agents',
			'notebook-charts',
			'notebook-files',
			'documents',
			'slides'
		]
	},
	{
		title: 'Code and Shell',
		pages: [
			'code',
			'code-sessions',
			'code-subtasks',
			'code-prs',
			'code-windows',
			'app-toolchest',
			'helpers',
			'to-do-list',
			'web-preview',
			'shell'
		]
	},
	{
		title: 'Skills',
		pages: ['skills', 'write-skills', 'graphics-skill', 'media-skills', 'video-skills']
	},
	{
		title: 'Jobs and backups',
		pages: [
			'jobs',
			'job-types',
			'github-requests',
			'email-research',
			'backups',
			'backup-drive',
			'backup-s3',
			'backup-sftp'
		]
	},
	{
		title: 'Pictures and 3D',
		pages: [
			'images',
			'image-editing',
			'textures',
			'materials',
			'3d-models',
			'3d-helper',
			'3d-delegate',
			'3d-generation',
			'viewers'
		]
	},
	{
		title: 'Music and sound',
		pages: ['music', 'music-scores', 'sound-effects', 'speech-replacement']
	},
	{
		title: 'Video',
		pages: [
			'video-generation',
			'video-sequence',
			'video-upscaling',
			'video-editing',
			'video-cut',
			'video-adjust',
			'video-speech',
			'transcript-viewer',
			'video-render'
		]
	},
	{
		title: 'Email, cameras and integrations',
		pages: [
			'integrations',
			'email',
			'google-workspace',
			'mcp-servers',
			'cameras',
			'camera-chat',
			'camera-log',
			'camera-alerts',
			'camera-pan-tilt'
		]
	},
	{
		title: 'Other devices and people',
		pages: [
			'remote-control',
			'other-computers',
			'guest-chat',
			'server-users',
			'remote-control-api',
			'remote-control-api-settings',
			'remote-control-api-voice'
		]
	},
	{
		title: 'Settings',
		pages: ['settings', 'settings-tools', 'saved-servers', 'api-keys', 'model-feedback']
	}
];

/** A page with this many sections lists them after its introduction. */
const LIST_SECTIONS_FROM = 5;
/** A card on the contents page shows this many pages, and folds the rest. */
const CARD_PAGES = 3;

/**
 * @typedef {{ name: string, title: string, description: string, body: string }} Page
 * @typedef {{ id: string, title: string, pages: Page[] }} Group
 */

/**
 * @param {string} name
 * @param {string} raw
 * @returns {Page}
 */
export function parsePage(name, raw) {
	const m = /^---\n([\s\S]*?)\n---\n?/.exec(raw);
	/** @type {Record<string, string>} */
	const front = {};
	for (const line of (m?.[1] ?? '').split('\n')) {
		const i = line.indexOf(':');
		if (i > 0) front[line.slice(0, i).trim()] = line.slice(i + 1).trim();
	}
	return {
		name,
		title: front.title ?? name,
		description: front.description ?? '',
		body: (m ? raw.slice(m[0].length) : raw).trim()
	};
}

/** @param {string} s */
const escape = (s) =>
	s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

/** @param {string} title */
export const anchor = (title) =>
	title
		.toLowerCase()
		.replace(/[^a-z0-9]+/g, '-')
		.replace(/^-|-$/g, '');

/**
 * Which copy of the site a page belongs to, when the site carries more than
 * one: a line naming it, with a link to the other copy.
 * @typedef {{ note: string, link: string, other: string, noindex?: boolean }} Version
 * `other` is the other copy's folder, from the site root: "next/" or "".
 * @typedef {{ depth?: number, version?: Version }} SiteOptions
 * `depth` is how many folders sit between the site root and the folder that
 * holds guide/ and showcase/: 0 for /guide/, 1 for /next/guide/.
 */

/**
 * The head tag and the line for a page in one copy of the site.
 * @param {Version | undefined} version
 * @param {string} siteUp the site root, from this page
 * @param {'guide' | 'showcase'} part the section the page is in
 */
export function versionParts(version, siteUp, part) {
	if (!version) return { head: '', line: '' };
	return {
		head: version.noindex ? '\n\t\t<meta name="robots" content="noindex" />' : '',
		line: `\n\t\t\t<p class="version-note">${escape(version.note)} <a href="${siteUp}${version.other}${part}/">${escape(version.link)}</a></p>`
	};
}

/**
 * GROUPS with the pages themselves. Throws on a page in no group, and on a
 * page GROUPS names that isn't there. `released` is an older release's guide,
 * which these GROUPS may not match: missing pages are skipped, and pages in no
 * group go last under "More".
 * @param {Page[]} pages
 * @param {boolean} released
 * @returns {Group[]}
 */
function groupPages(pages, released) {
	const byName = new Map(pages.map((p) => [p.name, p]));
	const groups = GROUPS.map(({ title, pages: names }) => ({
		id: anchor(title),
		title,
		pages: names.flatMap((name) => {
			const page = byName.get(name);
			byName.delete(name);
			if (!page && !released) throw new Error(`GROUPS: no page "${name}"`);
			return page ? [page] : [];
		})
	}));
	const rest = [...byName.values()].sort((a, b) => a.title.localeCompare(b.title));
	if (rest.length && !released) throw new Error(`${rest[0].name}: not listed in GROUPS`);
	return [...groups, { id: 'more', title: 'More', pages: rest }].filter((g) => g.pages.length);
}

/** The box guide.js filters the pages of `.guide-groups` with; it shows it. */
const FILTER = `<div class="guide-filter" hidden>
					<input type="search" placeholder="Filter pages" aria-label="Filter pages by title" autocomplete="off" />
					<p class="muted" aria-live="polite"></p>
				</div>`;

/**
 * The page's sidebar: every group, with the page's own open. Narrow screens
 * get it as one closed "Guide pages" menu; guide.js keeps it open on wide ones.
 * @param {Group[]} groups
 * @param {Page} page
 */
function renderSidebar(groups, page) {
	const items = groups
		.map((g) => {
			const links = g.pages
				.map((p) => {
					const current = p.name === page.name ? ' aria-current="page"' : '';
					return `<li><a href="../${p.name}/"${current}>${escape(p.title)}</a></li>`;
				})
				.join('\n\t\t\t\t\t\t\t');
			return `<details class="guide-group"${g.pages.includes(page) ? ' open' : ''}>
						<summary>${escape(g.title)}</summary>
						<ul>
							${links}
						</ul>
					</details>`;
		})
		.join('\n\t\t\t\t\t');
	return `<details class="guide-menu" open>
				<summary>Guide pages</summary>
				${FILTER}
				<nav class="guide-groups" aria-label="Guide pages">
					${items}
				</nav>
			</details>
			<script>
				if (!matchMedia('(min-width: 50rem)').matches)
					document.querySelector('.guide-menu').open = false;
			</script>`;
}

/**
 * The contents page's cards, one for each group.
 * @param {Group[]} groups
 */
function renderCards(groups) {
	/** @param {Page[]} pages */
	const list = (pages) =>
		`<ul>${pages.map((p) => `<li><a href="${p.name}/">${escape(p.title)}</a></li>`).join('')}</ul>`;
	return groups
		.map((g) => {
			// Folding a single page away would save nothing.
			const shown = g.pages.length > CARD_PAGES + 1 ? CARD_PAGES : g.pages.length;
			const rest = g.pages.slice(shown);
			const more = rest.length
				? `\n\t\t\t\t\t<details>\n\t\t\t\t\t\t<summary>${rest.length} more</summary>\n\t\t\t\t\t\t${list(rest)}\n\t\t\t\t\t</details>`
				: '';
			return `<section class="guide-group" id="${g.id}">
					<h2>${escape(g.title)}</h2>
					${list(g.pages.slice(0, shown))}${more}
				</section>`;
		})
		.join('\n\t\t\t\t');
}

/**
 * Give each section heading an id, and list the sections of a page that has
 * many between its introduction and the first of them.
 * @param {string} html
 */
function linkSections(html) {
	/** @type {Map<string, number>} */
	const seen = new Map();
	/** @type {string[]} */
	const sections = [];
	const body = html.replace(/<h([23])>([\s\S]*?)<\/h\1>/g, (_, level, text) => {
		const base = anchor(text.replace(/<[^>]+>/g, '').replace(/&[#a-z0-9]+;/g, ' ')) || 'section';
		const n = (seen.get(base) ?? 0) + 1;
		seen.set(base, n);
		const id = n === 1 ? base : `${base}-${n}`;
		if (level === '2') {
			sections.push(`<li><a href="#${id}">${text.replace(/<\/?a\b[^>]*>/g, '')}</a></li>`);
		}
		return `<h${level} id="${id}">${text}</h${level}>`;
	});
	if (sections.length < LIST_SECTIONS_FROM) return body;
	const toc = `<nav class="on-this-page" aria-label="On this page">
<p>On this page</p>
<ul>
${sections.join('\n')}
</ul>
</nav>
`;
	const at = body.indexOf('<h2 ');
	return body.slice(0, at) + toc + body.slice(at);
}

/**
 * Links to the pages before and after this one in its group.
 * @param {Group} group
 * @param {Page} page
 */
function renderNeighbours(group, page) {
	const i = group.pages.indexOf(page);
	/** @param {Page | undefined} p @param {'prev' | 'next'} rel @param {string} label */
	const link = (p, rel, label) =>
		p
			? `\n\t\t\t\t<a class="${rel}" rel="${rel}" href="../${p.name}/"><span>${label}</span> ${escape(p.title)}</a>`
			: '';
	const links =
		link(group.pages[i - 1], 'prev', 'Previous') + link(group.pages[i + 1], 'next', 'Next');
	if (!links) return '';
	return `
			<nav class="guide-neighbours" aria-label="${escape(group.title)}">${links}
			</nav>`;
}

/**
 * A page's Markdown as HTML, with the pages it names linked. Throws when it
 * names one that doesn't exist.
 * @param {Page} page
 * @param {Set<string>} names every page's name
 * @param {Marked} marked
 */
function renderBody(page, names, marked) {
	const html = /** @type {string} */ (marked.parse(page.body))
		// "see the `skills` page" links to that page.
		.replace(/<code>([a-z0-9-]+)<\/code> page/g, (_, name) => {
			if (!names.has(name)) throw new Error(`${page.name}: no page "${name}"`);
			return `<a href="../${name}/"><code>${name}</code></a> page`;
		})
		// So does a list item that starts with a page name ("- `models` — …").
		.replace(/<li><code>([a-z0-9-]+)<\/code>/g, (whole, name) =>
			names.has(name) ? `<li><a href="../${name}/"><code>${name}</code></a>` : whole
		);
	return linkSections(html);
}

/**
 * The whole document around a guide page or the contents.
 * @param {{ title: string, description: string, layout: string, content: string,
 *   footer?: string, top: string, contents: boolean }} doc
 * `top` is the folder that holds guide/ and showcase/, from this page.
 * @param {SiteOptions} options
 */
function renderDoc({ title, description, layout, content, footer = '', top, contents }, options) {
	const up = top + '../'.repeat(options.depth ?? 0);
	const v = versionParts(options.version, up, 'guide');
	return `<!doctype html>
<html lang="en">
	<head>
		<meta charset="utf-8" />
		<meta name="viewport" content="width=device-width, initial-scale=1" />
		<title>${title}</title>
		<meta name="description" content="${escape(description)}" />${v.head}
		<link rel="icon" href="${up}icon.png" />
		<link rel="stylesheet" href="${up}style.css" />
		<script src="${up}guide.js" defer></script>
	</head>
	<body>
		<main class="guide ${layout}">
			<header>
				<img src="${up}icon.png" alt="" />
				<a href="${up}">Haruspex</a>
				<nav class="section-tabs" aria-label="Site sections">
					<a href="${top}showcase/">Things you can do</a>
					<a class="on" aria-current="${contents ? 'page' : 'true'}" href="${top}guide/">User guide</a>
				</nav>
			</header>${v.line}
			${content}
			<footer>
				<a href="${up}">Home</a>
				<a href="${up}privacy/">Privacy policy</a>${footer}
			</footer>
		</main>
	</body>
</html>
`;
}

/**
 * Every page's HTML, keyed by its path under the output folder, and the
 * contents at index.html. Throws when a page points at a page that doesn't
 * exist, or is in no group.
 * @param {Page[]} pages
 * @param {SiteOptions & { released?: boolean }} [options]
 * @returns {Map<string, string>}
 */
export function renderGuide(pages, options = {}) {
	const groups = groupPages(pages, options.released ?? false);
	const names = new Set(pages.map((p) => p.name));
	const marked = new Marked({ gfm: true });
	/** @type {Map<string, string>} */
	const out = new Map();
	out.set(
		'index.html',
		renderDoc(
			{
				title: 'Haruspex user guide',
				description: 'How to set up and use Haruspex, by subject.',
				layout: 'guide-contents',
				top: '../',
				contents: true,
				content: `<h1>User guide</h1>
			<p class="lede">How to set up and use Haruspex, by subject.</p>
			${FILTER}
			<div class="guide-groups">
				${renderCards(groups)}
			</div>`
			},
			options
		)
	);
	for (const group of groups) {
		for (const page of group.pages) {
			const content = `<div class="guide-columns">
			${renderSidebar(groups, page)}
			<div class="guide-text">
			<p class="guide-crumb"><a href="../">User guide</a> / <a href="../#${group.id}">${escape(group.title)}</a></p>
			<article>
${renderBody(page, names, marked)}
			</article>${renderNeighbours(group, page)}
			</div>
			</div>`;
			out.set(
				`${page.name}/index.html`,
				renderDoc(
					{
						title: `${escape(page.title)} · Haruspex guide`,
						description: page.description,
						layout: 'guide-page',
						top: '../../',
						contents: false,
						content,
						footer: `\n\t\t\t\t<a href="https://github.com/tmac1973/haruspex/tree/main/docs/guide/${page.name}.md">Edit this page</a>`
					},
					options
				)
			);
		}
	}
	return out;
}

/** @param {string} dir */
export function readPages(dir) {
	return readdirSync(dir)
		.filter((f) => f.endsWith('.md'))
		.map((f) => parsePage(f.replace(/\.md$/, ''), readFileSync(join(dir, f), 'utf8')));
}

// Run as a command, not imported by the test.
const runAsScript = import.meta.url.endsWith(`/${process.argv[1]?.split('/').pop() ?? ''}`);
if (runAsScript) {
	const outDir = process.argv[2] ?? 'site/guide';
	const files = renderGuide(readPages('docs/guide'));
	rmSync(outDir, { recursive: true, force: true });
	for (const [path, html] of files) {
		const file = join(outDir, path);
		mkdirSync(join(file, '..'), { recursive: true });
		writeFileSync(file, html);
	}
	console.log(`Wrote ${files.size} guide pages to ${outDir}/`);
}
