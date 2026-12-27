/**
 * Messages (toasts) stay off the composer: after a push-to-talk that heard
 * nothing, the microphone and Send can be pressed again at once.
 */
import type { Page } from '@playwright/test';
import { test, expect, callsOf } from './fixtures';

test.use({
	settings: { codeLastRoot: '/e2e/project' },
	// The Code tab is hidden on Windows, and Playwright's desktop Chrome says
	// it is Windows.
	userAgent: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome'
});

const tab = (app: Page, name: string) => app.getByRole('tab', { name, exact: true }).click();

/** Each tab with a composer, and the way to it. */
const COMPOSERS: Record<string, (app: Page) => Promise<void>> = {
	Chat: async (app) => {
		await tab(app, 'Chat');
		// On a phone the list of chats leaves no room for the composer.
		await app.getByTitle('Collapse sidebar').click();
	},
	Notebooks: async (app) => {
		await tab(app, 'Notebooks');
		await app.getByRole('button', { name: '+ New' }).click();
		const name = app.getByLabel('New notebook title');
		await name.fill('Groceries');
		await name.press('Enter');
	},
	Shell: async (app) => {
		await tab(app, 'Shell');
		await app.getByRole('button', { name: 'Open assistant sidebar' }).click();
	},
	Code: async (app) => {
		await tab(app, 'Code');
		await app.getByRole('button', { name: 'New session' }).first().click();
		await app.getByRole('button', { name: 'Start session' }).click();
		await app.getByRole('button', { name: 'Hide sessions' }).click();
	}
};

const SIZES = {
	'1280 × 800': { width: 1280, height: 800 },
	'a phone': { width: 390, height: 844 }
};

for (const [size, viewport] of Object.entries(SIZES)) {
	test.describe(`at ${size}`, () => {
		test.use({ viewport });

		for (const [name, open] of Object.entries(COMPOSERS)) {
			test(`${name}: the mic and Send can be pressed under an error`, async ({ app }) => {
				await open(app);
				await app.evaluate(() =>
					window.__e2e!.mock('speech_to_text_transcribe', { text: '', notice: null })
				);
				const mic = app.locator('.mic-btn:visible');
				const error = app.getByRole('alert').filter({ hasText: 'No speech detected' });

				await mic.click();
				await expect(error).toBeVisible();

				// A click fails when something else would get it.
				await mic.click({ timeout: 3000 });
				await expect.poll(async () => (await callsOf(app, 'start_recording')).length).toBe(2);
				await app.locator('textarea:visible').fill('Hello');
				await app
					.getByRole('button', { name: 'Send', exact: true })
					.click({ trial: true, timeout: 3000 });
				await expect(error).toBeVisible();
			});
		}

		test('four long errors leave the composer free too', async ({ app }) => {
			await COMPOSERS.Chat(app);
			// None goes away while the next ones come.
			await app.clock.install();
			await app.clock.pauseAt(Date.now() + 60_000);
			const mic = app.locator('.mic-btn:visible');
			for (let i = 1; i <= 4; i++) {
				await app.evaluate((i) => {
					const refused = Promise.reject(
						new Error(`${i}: ${'the device did not answer '.repeat(20)}`)
					);
					refused.catch(() => {});
					window.__e2e!.mock('start_recording', refused);
				}, i);
				await mic.click({ timeout: 3000 });
				await expect(app.getByRole('alert')).toHaveCount(i);
			}
			await mic.click({ trial: true, timeout: 3000 });

			// The last one is reached by scrolling.
			const last = app.getByRole('alert').last();
			await last.getByRole('button', { name: 'Dismiss' }).click();
			await expect(app.getByRole('alert')).toHaveCount(3);
		});
	});
}
