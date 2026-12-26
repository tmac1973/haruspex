import { test, expect } from './fixtures';
import type { Page } from '@playwright/test';

/** Send the page an event as Rust would. */
const emit = (app: Page, event: string, payload: object) =>
	app.evaluate(
		([event, payload]) => {
			type Invoke = (cmd: string, args: object) => Promise<unknown>;
			const { invoke } = (window as never as { __TAURI_INTERNALS__: { invoke: Invoke } })
				.__TAURI_INTERNALS__;
			return invoke('plugin:event|emit', { event, payload });
		},
		[event, payload] as const
	);
const engine = (app: Page, event: object) =>
	emit(app, 'voice://conversation', { session: 1, ...event });
const calls = (app: Page, cmd: string) =>
	app.evaluate((cmd) => window.__e2e!.calls.filter((c) => c.cmd === cmd).length, cmd);

test.beforeEach(async ({ app }) => {
	await app.getByRole('tab', { name: 'Chat', exact: true }).click();
});

test('a conversation starts from the mic’s menu and goes on in another tab', async ({ app }) => {
	const mic = app.locator('.mic-btn:visible');
	await mic.click({ button: 'right' });
	await app.getByRole('menuitemcheckbox', { name: 'Conversation' }).click();

	const sign = app.getByRole('group', { name: 'Conversation' });
	await expect(sign).toContainText('Listening');
	await expect(mic).toHaveAttribute('title', /^Conversation in “.*”: Listening/);
	await engine(app, { type: 'UserSpeaking', seq: 1, speaking: true });
	await expect(sign).toContainText('Hearing you');

	// It stays on in another tab, and its sign leads back.
	await app.getByRole('tab', { name: 'Jobs', exact: true }).click();
	await expect(sign).toContainText('Hearing you');
	await sign.getByRole('button', { name: /Hearing you/ }).click();
	await expect(app.getByRole('tab', { name: 'Chat', exact: true })).toHaveAttribute(
		'aria-selected',
		'true'
	);

	await mic.click();
	await expect(sign).toBeHidden();
	expect(await calls(app, 'voice_conversation_stop')).toBeGreaterThan(0);
	expect(await calls(app, 'start_recording')).toBe(0);
});

test('Ctrl+Shift+F2 starts one in Chat only, and turns it off from any tab', async ({ app }) => {
	const sign = app.getByRole('group', { name: 'Conversation' });
	await app.getByRole('tab', { name: 'Jobs', exact: true }).click();
	await app.keyboard.press('Control+Shift+F2');
	await app.getByRole('tab', { name: 'Chat', exact: true }).click();
	await expect(sign).toBeHidden();
	expect(await calls(app, 'voice_conversation_start')).toBe(0);

	await app.keyboard.press('Control+Shift+F2');
	await expect(sign).toContainText('Listening');
	// Push-to-talk and constant listening keep off meanwhile.
	await app.keyboard.press('F2');
	await app.keyboard.press('Shift+F2');
	expect(await calls(app, 'start_recording')).toBe(0);
	expect(await calls(app, 'voice_listen_start')).toBe(0);

	await app.getByRole('tab', { name: 'Jobs', exact: true }).click();
	await app.keyboard.press('Control+Shift+F2');
	await expect(sign).toBeHidden();
});

test('a lost device turns it off and says so', async ({ app }) => {
	await app.keyboard.press('Control+Shift+F2');
	const sign = app.getByRole('group', { name: 'Conversation' });
	await expect(sign).toContainText('Listening');
	await engine(app, { type: 'Stopped', reason: 'Device' });
	await expect(sign).toBeHidden();
	await expect(app.getByText('The microphone or speakers were disconnected.')).toBeVisible();
});

test('the header’s sign keeps its × in a narrow window', async ({ app }) => {
	await app.setViewportSize({ width: 800, height: 600 });
	await app.locator('.mic-btn:visible').click({ button: 'right' });
	await app.getByRole('menuitemcheckbox', { name: 'Conversation' }).click();
	const sign = app.getByRole('group', { name: 'Conversation' });
	await expect(sign).toContainText('Listening');

	await engine(app, { type: 'Held', held: true });
	await expect(sign).toContainText('On hold while audio plays');
	const inside = await app.evaluate(() => {
		const right = (sel: string) => document.querySelector(sel)!.getBoundingClientRect().right;
		return {
			off: right('.conversation-badge') - right('.conversation-badge .off'),
			header: window.innerWidth - right('.header-right')
		};
	});
	expect(inside.off).toBeGreaterThanOrEqual(0);
	expect(inside.header).toBeGreaterThanOrEqual(0);
	await sign.getByRole('button', { name: 'Turn the conversation off' }).click();
	await expect(sign).toHaveCount(0);
});
