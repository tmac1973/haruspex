#!/usr/bin/env node
// Writes `latest.json`, the manifest Tauri's updater reads, for one release,
// and uploads it beside the release's other assets.
//
//   node scripts/updater-manifest.mjs <tag> [--repo owner/name] [--dry-run]
//
// Run by the release workflow once every platform's build has finished. Each
// build uploads its updater bundle with a `.sig` beside it (minisign, made with
// TAURI_SIGNING_PRIVATE_KEY); this pairs them up. A platform whose build
// failed is left out, and the app on that platform keeps linking to the
// release page. The app reads the manifest from `releases/latest/download/`,
// so a draft is never offered: only a published release is "latest".
//
// deb and rpm have no entry on purpose: those installs update through their
// package manager (`src-tauri/src/app_update.rs`).

import { execFileSync } from 'node:child_process';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

/**
 * Which updater targets each kind of bundle serves. The first key is the
 * plain `{os}-{arch}` the updater falls back to; the second names the
 * installer, which the updater tries first.
 */
const BUNDLES = [
	{
		suffix: '-setup.exe',
		arch: (n) => arch(n),
		keys: (a) => [`windows-${a}`, `windows-${a}-nsis`]
	},
	{ suffix: '.msi', arch: (n) => arch(n), keys: (a) => [`windows-${a}-msi`] },
	{ suffix: '.app.tar.gz', arch: (n) => arch(n), keys: (a) => [`darwin-${a}`, `darwin-${a}-app`] },
	{ suffix: '.AppImage', arch: (n) => arch(n), keys: (a) => [`linux-${a}`, `linux-${a}-appimage`] }
];

/** Tauri's bundle names carry the arch as Rust or Debian spell it. */
function arch(name) {
	if (/aarch64|arm64/i.test(name)) return 'aarch64';
	if (/x86_64|x64|amd64/i.test(name)) return 'x86_64';
	return null;
}

/**
 * Builds the manifest from a release's assets: `[{ name, url }]` and the text
 * of each `.sig`, keyed by the bundle's name. Throws when no platform has
 * both a bundle and a signature.
 */
export function buildManifest({ version, notes, pubDate, assets, signatures }) {
	const platforms = {};
	for (const asset of assets) {
		const bundle = BUNDLES.find((b) => asset.name.endsWith(b.suffix));
		if (!bundle) continue;
		const signature = signatures[asset.name];
		const a = bundle.arch(asset.name);
		if (!signature || !a) continue;
		for (const key of bundle.keys(a)) {
			platforms[key] = { url: asset.url, signature: signature.trim() };
		}
	}
	if (Object.keys(platforms).length === 0) {
		throw new Error('no signed updater bundles in the release');
	}
	return { version: version.replace(/^v/, ''), notes, pub_date: pubDate, platforms };
}

function gh(args, opts = {}) {
	return execFileSync('gh', args, { encoding: 'utf8', ...opts });
}

function main() {
	const argv = process.argv.slice(2);
	const tag = argv.find((a) => !a.startsWith('--'));
	const repoAt = argv.indexOf('--repo');
	const repo = repoAt >= 0 ? argv[repoAt + 1] : process.env.GITHUB_REPOSITORY;
	const dryRun = argv.includes('--dry-run');
	if (!tag || !repo) {
		console.error('usage: updater-manifest.mjs <tag> [--repo owner/name] [--dry-run]');
		process.exit(2);
	}

	const release = JSON.parse(gh(['release', 'view', tag, '--repo', repo, '--json', 'assets']));
	const names = release.assets.map((a) => a.name);
	const dir = mkdtempSync(join(tmpdir(), 'updater-manifest-'));
	const signatures = {};
	for (const name of names.filter((n) => n.endsWith('.sig'))) {
		gh(['release', 'download', tag, '--repo', repo, '--pattern', name, '--dir', dir]);
		signatures[name.slice(0, -'.sig'.length)] = execFileSync('cat', [join(dir, name)], {
			encoding: 'utf8'
		});
	}
	// The published URL, not the draft's: the updater only ever reads a
	// published release, and a draft's asset URLs change when it is published.
	const assets = names.map((name) => ({
		name,
		url: `https://github.com/${repo}/releases/download/${tag}/${encodeURIComponent(name)}`
	}));
	const manifest = buildManifest({
		version: tag,
		notes: `See https://github.com/${repo}/releases/tag/${tag}`,
		pubDate: new Date().toISOString(),
		assets,
		signatures
	});
	const out = join(dir, 'latest.json');
	writeFileSync(out, JSON.stringify(manifest, null, 2) + '\n');
	console.warn(`latest.json for ${tag}: ${Object.keys(manifest.platforms).join(', ')}`);
	if (dryRun) {
		process.stdout.write(JSON.stringify(manifest, null, 2) + '\n');
		return;
	}
	gh(['release', 'upload', tag, out, '--repo', repo, '--clobber'], { stdio: 'inherit' });
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
	main();
}
