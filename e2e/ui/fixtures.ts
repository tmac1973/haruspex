import { test as base, expect, type Page } from '@playwright/test';
import { FAKE_LLM_PORT } from '../../playwright.config';

export const FAKE_LLM = `http://127.0.0.1:${FAKE_LLM_PORT}`;

/** Remote mode pointed at the fake LLM: no local server, no first-run wizard. */
export const SEEDED_SETTINGS = {
	dismissedStartupNotice: true,
	inferenceBackend: {
		mode: 'remote',
		remoteBaseUrl: FAKE_LLM,
		remoteServers: [
			{
				url: FAKE_LLM,
				name: '',
				apiKeyId: null,
				hidden: false,
				models: {
					'fake-model': {
						contextSize: 32768,
						contextSource: 'manual',
						vision: false,
						visionSource: 'manual',
						updatedAt: 0
					}
				}
			}
		],
		remoteModelId: 'fake-model',
		remoteBackendKind: 'generic'
	}
};

/**
 * A page with the settings seeded before the app loads, and a check after
 * each test that nothing called an IPC command the mock table lacks.
 */
export const test = base.extend<{
	app: Page;
	settings: Record<string, unknown>;
	runs: 'window' | 'browser';
	session: Record<string, unknown>;
}>({
	/** Settings merged over SEEDED_SETTINGS for one test, with `test.use`. */
	settings: [{}, { option: true }],
	/** The app's own window, or a browser on Remote control. */
	runs: ['window', { option: true }],
	/** Who is signed in to a browser page. */
	session: [{ role: 'owner' }, { option: true }],
	app: async ({ page, settings, runs, session }, use) => {
		const missing: string[] = [];
		page.on('console', (m) => {
			const hit = /e2e: no mock for IPC command "([^"]+)"/.exec(m.text());
			if (hit) missing.push(hit[1]);
		});
		page.on('pageerror', (e) => {
			const hit = /e2e: no mock for IPC command "([^"]+)"/.exec(e.message);
			if (hit) missing.push(hit[1]);
		});
		// Nothing leaves this machine: the update check, image fetches and the
		// like are aborted, so a test can never pass or fail on the internet.
		const outside: string[] = [];
		await page.route('**/*', (route) => {
			const host = new URL(route.request().url()).hostname;
			if (host === 'localhost' || host === '127.0.0.1') return route.continue();
			outside.push(route.request().url());
			return route.abort('blockedbyclient');
		});
		await page.addInitScript(
			({ settings, runs, session }) => {
				window.__e2eRuns = runs;
				window.__e2eSession = session;
				if (!sessionStorage.getItem('e2e-seeded')) {
					localStorage.clear();
					localStorage.setItem('haruspex-settings', JSON.stringify(settings));
					sessionStorage.setItem('e2e-seeded', '1');
				}
			},
			{ settings: { ...SEEDED_SETTINGS, ...settings }, runs, session }
		);
		await page.goto('/');
		await use(page);
		expect([...new Set(missing)], 'IPC commands with no mock').toEqual([]);
		test
			.info()
			.annotations.push(
				...[...new Set(outside)].map((url) => ({ type: 'blocked request', description: url }))
			);
	}
});

/** Send the page an event as Rust would. */
export const emit = (app: Page, event: string, payload: object) =>
	app.evaluate(
		([event, payload]) => {
			type Invoke = (cmd: string, args: object) => Promise<unknown>;
			const { invoke } = (window as never as { __TAURI_INTERNALS__: { invoke: Invoke } })
				.__TAURI_INTERNALS__;
			return invoke('plugin:event|emit', { event, payload });
		},
		[event, payload] as const
	);

/** The arguments of each call the page made to an IPC command. */
export const callsOf = (app: Page, cmd: string) =>
	app.evaluate(
		(cmd) => window.__e2e!.calls.filter((c) => c.cmd === cmd).map((c) => c.args ?? {}),
		cmd
	);

/** The header's buttons that reach past the edge of the screen. */
export const offScreen = (app: Page) =>
	app.locator('header').evaluate((header) =>
		[...header.querySelectorAll('button')]
			.map((b) => ({
				name: b.getAttribute('aria-label') ?? b.title,
				box: b.getBoundingClientRect()
			}))
			.filter(({ box }) => box.right > innerWidth || box.left < 0)
			.map(({ name, box }) => `${name}: ${Math.round(box.left)} to ${Math.round(box.right)}`)
	);

export { expect };
