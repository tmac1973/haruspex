import { fileURLToPath } from 'node:url';
import type { Page, PageAssertionsToHaveScreenshotOptions } from '@playwright/test';
import { test, expect, useScenario } from './fixtures';

/**
 * Screenshots of the main pages, compared with committed baselines. Fonts and
 * rendering differ between machines, so these run only inside the pinned
 * Playwright image (`npm run e2e:ui:visual`, and CI's e2e-ui job), where the
 * baselines were made. Remake them with
 * `npm run e2e:ui:visual -- --update-snapshots=all`: plain `--update-snapshots`
 * skips a baseline that still passes within the tolerance, so it goes stale.
 */
/** What changes from run to run: timings, and token counts that follow the date in the prompt. */
const VOLATILE = ['.elapsed', '.tok-rate', '.context-indicator'];

/** Holds each volatile element to one width, so its digits can't move the layout (#1415). */
const FIXED_WIDTHS = fileURLToPath(new URL('./visual.css', import.meta.url));

/** Options for every screenshot here: the volatile parts masked and held to one size. */
function shotOptions(app: Page, extraMasks: string[] = []): PageAssertionsToHaveScreenshotOptions {
	return {
		mask: [...VOLATILE, ...extraMasks].map((s) => app.locator(s)),
		stylePath: FIXED_WIDTHS
	};
}

test.describe('@visual', () => {
	test.skip(!process.env.E2E_VISUAL, 'screenshots run in the pinned Playwright image only');

	test('chat with an answer', async ({ app }) => {
		await useScenario('chat-hello');
		const input = app.getByPlaceholder(/Type a message/);
		await input.fill('hello there');
		await input.press('Enter');
		await expect(app.getByText('Hello from the fake model.', { exact: false })).toBeVisible();
		await expect(app).toHaveScreenshot('chat.png', shotOptions(app));
	});

	test('settings', async ({ app }) => {
		await app.getByRole('button', { name: 'Settings' }).click();
		await expect(app.getByRole('heading', { level: 2 }).first()).toBeVisible();
		await expect(app).toHaveScreenshot('settings.png', shotOptions(app));
	});

	test('jobs, empty', async ({ app }) => {
		await app
			.getByRole('tab', { name: 'Jobs' })
			.or(app.getByRole('button', { name: 'Jobs' }))
			.first()
			.click();
		await expect(app.getByRole('button', { name: '+ New' })).toBeVisible();
		await expect(app).toHaveScreenshot('jobs.png', shotOptions(app));
	});

	// The header holds every button the open tab needs; this catches it
	// outgrowing the window again. The log text itself changes run to run.
	test('logs', async ({ app }) => {
		await app.getByTitle('Sidecar Logs').first().click();
		await app.getByRole('button', { name: 'Image', exact: true }).click();
		await expect(app.getByRole('heading', { name: /Logs/ })).toBeVisible();
		await expect(app).toHaveScreenshot('logs.png', shotOptions(app, ['.log-area']));
	});
});
