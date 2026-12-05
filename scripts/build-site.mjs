#!/usr/bin/env node
// Build the two copies of the user guide and "Things you can do" that the
// website carries, into site/:
//
//   /guide/, /showcase/            the latest release, from its tag
//   /next/guide/, /next/showcase/  main: what the next release will have
//
// The Markdown is read from the release tag with `git archive`, and rendered
// by this checkout's scripts, so an old release gets today's page layout.
// When the next release is published, /guide/ moves to it on its own.
// Run by .github/workflows/pages.yml.
//
// Usage: node scripts/build-site.mjs [release tag, default the newest v* tag]

import { execFileSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { readPages, renderGuide } from './build-guide.mjs';
import { renderShowcase } from './build-showcase.mjs';

/** @param {string[]} args */
const git = (args) => execFileSync('git', args, { encoding: 'utf8' }).trim();

/**
 * Render one copy of the site from a folder holding guide/ and showcase/.
 * @param {string} docs
 * @param {string} out the folder guide/ and showcase/ go into
 * @param {import('./build-guide.mjs').SiteOptions & { released?: boolean }} options
 */
function buildCopy(docs, out, options) {
	const guidePages = readPages(join(docs, 'guide'));
	const guide = new Set(guidePages.map((p) => p.name));
	const showcase = existsSync(join(docs, 'showcase'))
		? renderShowcase(readPages(join(docs, 'showcase')), guide, options)
		: new Map();
	/** @type {[string, Map<string, string>][]} */
	const parts = [
		['guide', renderGuide(guidePages, options)],
		['showcase', showcase]
	];
	for (const [part, files] of parts) {
		rmSync(join(out, part), { recursive: true, force: true });
		for (const [path, html] of files) {
			const file = join(out, part, path);
			mkdirSync(join(file, '..'), { recursive: true });
			writeFileSync(file, html);
		}
		console.log(`Wrote ${files.size} ${part} pages to ${join(out, part)}/`);
	}
	if (existsSync(join(docs, 'showcase/media'))) {
		cpSync(join(docs, 'showcase/media'), join(out, 'showcase/media'), { recursive: true });
	}
}

const tag =
	process.argv[2] || git(['tag', '--list', 'v[0-9]*', '--sort=-v:refname']).split('\n')[0] || '';
if (!/^v\d+\.\d+\.\d+$/.test(tag)) throw new Error(`no release tag to build from ("${tag}")`);
const version = tag.slice(1);

const released = mkdtempSync(join(tmpdir(), 'haruspex-docs-'));
try {
	const archive = join(released, 'docs.tar');
	const paths = ['docs/guide', 'docs/showcase'].filter(
		(p) => git(['ls-tree', '--name-only', tag, p]) !== ''
	);
	git(['archive', '--format=tar', '-o', archive, tag, ...paths]);
	execFileSync('tar', ['-xf', archive, '-C', released]);

	buildCopy(join(released, 'docs'), 'site', {
		released: true,
		version: {
			note: `For Haruspex ${version}.`,
			link: 'Next release',
			other: 'next/'
		}
	});
	rmSync('site/next', { recursive: true, force: true });
	buildCopy('docs', 'site/next', {
		depth: 1,
		version: {
			note: `Unreleased: for the version after ${version}.`,
			link: `Back to ${version}`,
			other: '',
			noindex: true
		}
	});
} finally {
	rmSync(released, { recursive: true, force: true });
}
