import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { hook } from '../api.mjs';
import { REMOTE, seed } from '../helpers.mjs';
import { e2eDataDirs } from '../wdio.conf.mjs';

/**
 * The settings live in the database, and the window's other saved keys in a
 * file, which every build shares (issue #562): a dev build and a packaged one
 * load the frontend from different origins, so each has its own
 * `localStorage`. Emptying `localStorage` and reloading is what a different
 * origin looks like to the app. The file may still have a copy of the
 * settings from before they moved; `seed` leaves one there too.
 */
describe('settings and saved keys', () => {
	const file = join(e2eDataDirs()[0], 'webview-store.json');
	const saved = () => (existsSync(file) ? JSON.parse(readFileSync(file, 'utf8')).items : {});

	it('come back in a webview whose localStorage is empty', async () => {
		await seed({ ...REMOTE, ttsVoice: 'bm_george' });
		expect(JSON.parse(saved()['haruspex-settings']).ttsVoice).toBe('bm_george');

		// A change made in the app reaches the file.
		await (await $('button=Jobs')).click();
		await browser.waitUntil(() => saved()['haruspex.activeTab'] === 'jobs', {
			timeout: 10_000,
			timeoutMsg: 'switching to Jobs never reached webview-store.json'
		});

		await browser.execute(() => {
			localStorage.clear();
			location.reload();
		});
		await browser.pause(500);
		await browser.waitUntil(
			() =>
				browser.execute(() => document.readyState === 'complete' && !!window.__haruspexSavedLoaded),
			{ timeout: 30_000, timeoutMsg: 'the app did not come back after the reload' }
		);
		const restored = await browser.execute(() => ({
			settings: localStorage.getItem('haruspex-settings'),
			tab: localStorage.getItem('haruspex.activeTab')
		}));
		expect(JSON.parse(restored.settings).ttsVoice).toBe('bm_george');
		expect(restored.tab).toBe('jobs');
		await (await $('button=Jobs')).waitForDisplayed({ timeout: 30_000 });
	});

	it('stay as they are when an editor window opens, whatever the file has', async () => {
		await seed({ ...REMOTE, ttsVoice: 'bm_george' });
		const main = await browser.getWindowHandle();
		await hook('updateSettings', { ttsVoice: 'af_bella' });
		expect(JSON.parse(saved()['haruspex-settings']).ttsVoice).toBe('bm_george');

		const root = mkdtempSync(join(tmpdir(), 'haruspex-e2e-editor-'));
		try {
			// As `openAppWindow` asks for one.
			await browser.execute(
				(url) =>
					window.__TAURI_INTERNALS__.invoke('app_window_open', {
						spec: {
							label: 'editor-e2e',
							url,
							title: 'editor',
							width: 900,
							height: 600,
							x: null,
							y: null
						}
					}),
				`/editor?root=${encodeURIComponent(root)}`
			);
			let editor = null;
			await browser.waitUntil(
				async () => {
					editor = (await browser.getWindowHandles()).find((h) => h !== main) ?? null;
					return editor !== null;
				},
				{ timeout: 30_000, timeoutMsg: 'the editor window never opened' }
			);
			await browser.switchToWindow(editor);
			await browser.waitUntil(() => browser.execute(() => !!window.__haruspexSavedLoaded), {
				timeout: 30_000,
				timeoutMsg: 'the editor window never loaded its saved keys'
			});
			await browser.switchToWindow(main);
			// The main window saves all it holds with its next change, so this
			// shows what it took from the storage it shares with the editor.
			await browser.pause(500);
			await hook('updateSettings', { shellMaxIterations: 33 });
			const now = await browser.execute(() =>
				JSON.parse(localStorage.getItem('haruspex-settings') ?? '{}')
			);
			expect(now.shellMaxIterations).toBe(33);
			expect(now.ttsVoice).toBe('af_bella');
		} finally {
			rmSync(root, { recursive: true, force: true });
		}
	});
});
