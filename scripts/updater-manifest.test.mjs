import test from 'node:test';
import assert from 'node:assert/strict';
import { buildManifest } from './updater-manifest.mjs';

const base = 'https://github.com/o/r/releases/download/v0.3.0/';
const asset = (name) => ({ name, url: base + encodeURIComponent(name) });

test('maps each signed bundle to its updater targets', () => {
	const names = [
		'Haruspex_0.3.0_x64-setup.exe',
		'Haruspex_0.3.0_x64_en-US.msi',
		'Haruspex_aarch64.app.tar.gz',
		'Haruspex_0.3.0_amd64.AppImage',
		'Haruspex_0.3.0_amd64.deb',
		'Haruspex-0.3.0-1.x86_64.rpm',
		'Haruspex_0.3.0_aarch64.dmg'
	];
	const signatures = Object.fromEntries(names.map((n) => [n, `sig of ${n}\n`]));
	const m = buildManifest({
		version: 'v0.3.0',
		notes: 'n',
		pubDate: '2026-12-15T00:00:00Z',
		assets: names.map(asset),
		signatures
	});
	assert.equal(m.version, '0.3.0');
	assert.deepEqual(Object.keys(m.platforms).sort(), [
		'darwin-aarch64',
		'darwin-aarch64-app',
		'linux-x86_64',
		'linux-x86_64-appimage',
		'windows-x86_64',
		'windows-x86_64-msi',
		'windows-x86_64-nsis'
	]);
	assert.equal(m.platforms['windows-x86_64'].url, base + 'Haruspex_0.3.0_x64-setup.exe');
	assert.equal(m.platforms['windows-x86_64-msi'].signature, 'sig of Haruspex_0.3.0_x64_en-US.msi');
	assert.equal(m.platforms['darwin-aarch64'].url, base + 'Haruspex_aarch64.app.tar.gz');
});

test('leaves out a bundle with no signature', () => {
	const m = buildManifest({
		version: '0.3.0',
		assets: [asset('Haruspex_0.3.0_x64-setup.exe'), asset('Haruspex_0.3.0_amd64.AppImage')],
		signatures: { 'Haruspex_0.3.0_amd64.AppImage': 's' }
	});
	assert.deepEqual(Object.keys(m.platforms).sort(), ['linux-x86_64', 'linux-x86_64-appimage']);
});

test('refuses a release with nothing signed', () => {
	assert.throws(
		() => buildManifest({ version: '0.3.0', assets: [asset('a.AppImage')], signatures: {} }),
		/no signed updater bundles/
	);
});
