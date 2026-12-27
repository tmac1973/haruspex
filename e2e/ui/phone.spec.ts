/** Remote control on a phone: what a finger needs is on the screen. */
import type { Page } from '@playwright/test';
import { test, expect } from './fixtures';

/** As high as Chrome's address bar on Android. */
const ADDRESS_BAR = 56;

test.use({
	runs: 'browser',
	hasTouch: true,
	isMobile: true,
	viewport: { width: 360, height: 616 },
	settings: { codeLastRoot: '/e2e/project' },
	userAgent:
		'Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/147.0.0.0 Mobile Safari/537.36'
});

/**
 * Lay the page out as a phone does while its address bar shows: `vh` counts
 * the strip behind the bar, `dvh` doesn't. Chromium's phone emulation has no
 * bar, so the page's own styles are told about it.
 */
const showAddressBar = (app: Page) =>
	app.evaluate((bar) => {
		for (const style of document.querySelectorAll('style')) {
			style.textContent = style.textContent!.replace(
				/(?<![\w.])(\d+)vh\b/g,
				(_, n) => `calc(${n}vh + ${(Number(n) / 100) * bar}px)`
			);
		}
	}, ADDRESS_BAR);

const tab = (app: Page, name: string) => app.getByRole('tab', { name, exact: true });

test('the chat box and its buttons are on the screen', async ({ app }) => {
	await tab(app, 'Chat').tap();
	await showAddressBar(app);

	const box = app.getByPlaceholder(/^Type a message/);
	await expect(box).toBeInViewport({ ratio: 1 });
	expect((await box.boundingBox())!.width).toBeGreaterThan(250);
	for (const button of [
		app.locator('.mic-btn:visible'),
		app.getByRole('button', { name: 'More ways to talk' }),
		app.getByRole('button', { name: 'Send', exact: true })
	]) {
		await expect(button).toBeInViewport({ ratio: 1 });
	}
});

test('the list of chats opens over the chat, and closes once one is picked', async ({ app }) => {
	await tab(app, 'Chat').tap();
	const search = app.getByRole('searchbox', { name: 'Search chats' });
	const box = app.getByPlaceholder(/^Type a message/);
	await expect(box).toBeVisible();
	await expect(search).toBeHidden();
	const wide = (await box.boundingBox())!.width;

	await app.getByTitle('Expand sidebar').tap();
	await expect(search).toBeInViewport({ ratio: 1 });
	expect((await box.boundingBox())!.width).toBeGreaterThanOrEqual(wide);
	await app.getByRole('button', { name: '+ New Chat' }).tap();
	await expect(search).toBeHidden();
});

test('a Code session has the screen, and its list keeps out of the way', async ({ app }) => {
	await tab(app, 'Code').tap();
	await showAddressBar(app);
	await expect(app.getByRole('searchbox', { name: 'Search sessions' })).toBeHidden();
	await app.getByRole('button', { name: 'New session', exact: true }).tap();
	await app.getByRole('button', { name: 'Start session' }).tap();

	const box = app.getByRole('textbox', { name: 'Message' });
	await expect(box).toBeInViewport({ ratio: 1 });
	expect((await box.boundingBox())!.width).toBeGreaterThan(250);
	await expect(app.locator('.mic-btn:visible')).toBeInViewport({ ratio: 1 });
	await expect(app.getByRole('button', { name: 'Send', exact: true })).toBeInViewport({ ratio: 1 });

	await app.getByRole('button', { name: 'Show sessions' }).tap();
	await expect(app.getByRole('searchbox', { name: 'Search sessions' })).toBeInViewport({
		ratio: 1
	});
});
