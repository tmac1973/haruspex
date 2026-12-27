import { test, expect, callsOf, emit } from './fixtures';
import type { Page } from '@playwright/test';

const engine = (app: Page, event: object) =>
	emit(app, 'voice://conversation', { session: 1, ...event });
const calls = async (app: Page, cmd: string) => (await callsOf(app, cmd)).length;
const talk = (app: Page) => app.getByRole('group', { name: 'Conversation' });
const tab = (app: Page, name: string) => app.getByRole('tab', { name, exact: true });
/** The user has said `text`, over nothing. */
const say = (app: Page, seq: number, text: string) =>
	engine(app, { type: 'Utterance', seq, text, interrupted: false, quiet_ms: 5000, clean: true });

test.use({
	settings: { codeLastRoot: '/e2e/project' },
	// The Code tab is hidden on Windows, and Playwright's desktop Chrome says
	// it is Windows.
	userAgent: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome'
});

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

	// The mic there isn't the conversation's: it can't be used until that ends.
	await tab(app, 'Shell').click();
	await app.keyboard.press('Control+Shift+A');
	await expect(mic).toHaveAttribute('title', /^The conversation in “.*” uses the microphone$/);
	await expect(mic).toBeDisabled();
	await expect(mic).not.toHaveClass(/talk-/);
	await sign.getByRole('button', { name: /Hearing you/ }).click();
	await expect(app.getByRole('tab', { name: 'Chat', exact: true })).toHaveAttribute(
		'aria-selected',
		'true'
	);
	await expect(mic).toHaveClass(/talk-hearing/);

	await mic.click();
	await expect(sign).toBeHidden();
	expect(await calls(app, 'voice_conversation_stop')).toBeGreaterThan(0);
	expect(await calls(app, 'start_recording')).toBe(0);
});

test('Ctrl+Shift+F2 starts one where there is a chat, and turns it off from any tab', async ({
	app
}) => {
	const sign = app.getByRole('group', { name: 'Conversation' });
	for (const [name, why] of [
		['Jobs', 'No chat to talk to here'],
		['Code', 'Open a Code session to talk to it'],
		['Notebooks', 'Open a notebook to talk to its agent']
	]) {
		await tab(app, name).click();
		await app.keyboard.press('Control+Shift+F2');
		await expect(app.getByText(why)).toBeVisible();
	}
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

test('“hold on” pauses it, and both signs say how it goes on', async ({ app }) => {
	await app.keyboard.press('Control+Shift+F2');
	const sign = talk(app);
	const mic = app.locator('.mic-btn:visible');
	await expect(sign).toContainText('Listening');
	await say(app, 1, 'Hold on.');
	await expect(sign).toContainText("Paused. Say “I'm back”.");
	await expect(mic).toHaveAttribute('title', /Paused\. Say “I'm back”\./);
	await expect(mic).toHaveClass(/talk-held/);

	await say(app, 2, 'What is the weather?');
	await expect(sign).toContainText('Paused');
	expect(await calls(app, 'chat_send_turn')).toBe(0);
	await say(app, 3, "I'm back!");
	await expect(sign).not.toContainText('Paused');
	const spoken = (await callsOf(app, 'voice_conversation_say')).map((c) => JSON.stringify(c));
	expect(spoken).toHaveLength(2);
	expect(spoken[0]).toContain("Okay, I'll wait.");
	expect(spoken[1]).toContain("I'm here.");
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

test('one in the Shell opens the assistant, and what is said goes to its turn', async ({ app }) => {
	await tab(app, 'Shell').click();
	await app.keyboard.press('Control+Shift+F2');
	await expect(talk(app)).toContainText('Listening');
	const mic = app.locator('.mic-btn:visible');
	await expect(mic).toHaveAttribute('title', /^Conversation in “.*”: Listening/);

	await say(app, 1, 'What does this error mean?');
	await expect.poll(() => calls(app, 'shell_send_turn')).toBe(1);
	expect(await callsOf(app, 'shell_send_turn')).toMatchObject([
		{ req: { sessionId: '1', content: 'What does this error mean?', spoken: true } }
	]);
	await expect(talk(app)).toContainText('Working');

	// Said while it works, the words wait in the thread until the turn takes them.
	await say(app, 2, 'Only the last one.');
	await expect(app.getByTitle('Given to the assistant at its next step.')).toContainText(
		'Only the last one.'
	);
	expect(await callsOf(app, 'shell_steer_turn')).toEqual([
		{ sessionId: '1', message: 'Only the last one.' }
	]);

	// It goes on in another tab, and its sign leads back.
	await tab(app, 'Jobs').click();
	await talk(app)
		.getByRole('button', { name: /Working/ })
		.click();
	await expect(app.getByRole('tab', { name: /^Shell ●/ })).toHaveAttribute('aria-selected', 'true');
	await mic.click();
	await expect(talk(app)).toBeHidden();
});

test('one in Code belongs to its session, and ends when that is closed', async ({ app }) => {
	await tab(app, 'Code').click();
	await app.getByRole('button', { name: 'New session' }).first().click();
	await app.getByRole('button', { name: 'Start session' }).click();
	await app.locator('.mic-btn:visible').click({ button: 'right' });
	await app.getByRole('menuitemcheckbox', { name: 'Conversation' }).click();
	await expect(talk(app)).toContainText('Listening');

	await say(app, 1, 'Run the tests.');
	await expect.poll(() => calls(app, 'code_send_turn')).toBe(1);
	expect(await callsOf(app, 'code_send_turn')).toMatchObject([{ req: { spoken: true } }]);
	await expect(app.getByRole('paragraph').filter({ hasText: 'Run the tests.' })).toBeVisible();
	await say(app, 2, 'Only the unit tests.');
	await expect.poll(() => calls(app, 'code_steer_turn')).toBe(1);
	expect(await callsOf(app, 'code_steer_turn')).toMatchObject([
		{ message: 'Only the unit tests.' }
	]);

	await app.getByRole('button', { name: /^Close project/ }).click();
	await expect(talk(app)).toBeHidden();
	expect(await calls(app, 'voice_conversation_stop')).toBeGreaterThan(0);
});

test('one in a notebook is told of its own notebook only', async ({ app }) => {
	await tab(app, 'Notebooks').click();
	for (const title of ['Work', 'Trip']) {
		await app.getByRole('button', { name: '+ New' }).click();
		const name = app.getByLabel('New notebook title');
		await name.fill(title);
		await name.press('Enter');
		await expect(app.getByLabel('Notebook title')).toHaveValue(title);
	}
	const panel = app.getByRole('complementary', { name: 'Notebook chat' });
	await panel.getByRole('button', { name: 'Hide the chat' }).click();
	await app.keyboard.press('Control+Shift+F2');
	await expect(panel).toBeVisible();
	await expect(talk(app)).toContainText('Listening');

	// Another notebook opens: the conversation stays with the first.
	await app.getByRole('button', { name: /^Work/ }).first().click();
	await expect(app.getByLabel('Notebook title')).toHaveValue('Work');
	await say(app, 1, 'Add a card about speakers.');
	await expect.poll(() => calls(app, 'notebook_chat_send')).toBe(1);
	expect(await callsOf(app, 'notebook_chat_send')).toMatchObject([
		{ content: 'Add a card about speakers.', spoken: true }
	]);
	await expect(panel.getByText('Add a card about speakers.')).toBeHidden();
	await talk(app)
		.getByRole('button', { name: /Working/ })
		.click();
	await expect(app.getByLabel('Notebook title')).toHaveValue('Trip');
	await expect(panel.getByText('Add a card about speakers.')).toBeVisible();
});

test('its settings are reached and changed with the keyboard, and say what they are', async ({
	app
}) => {
	await app.getByRole('button', { name: 'Settings' }).click();
	const rail = app.getByRole('navigation', { name: 'Settings categories' });
	await rail.getByRole('button', { name: 'Audio' }).click();
	const voice = app.getByRole('combobox', { name: 'Conversation voice' });
	await expect(voice).toHaveValue('pocket:anna');
	const all = app.getByRole('checkbox', { name: 'Read whole replies aloud' });
	await expect(all).toHaveAccessibleDescription(/^Reads tables, lists and all of what you approve/);
	await expect(all).not.toBeChecked();

	await voice.focus();
	await app.keyboard.press('Tab');
	await expect(all).toBeFocused();
	await app.keyboard.press('Space');
	await expect(all).toBeChecked();

	await app.keyboard.press('Shift+Tab');
	await app.keyboard.type('Bill');
	await expect(voice).toHaveValue('pocket:bill');
});

test.describe('in a narrow window', () => {
	test.use({ viewport: { width: 800, height: 600 } });

	test('a notice leaves the conversation’s sign free', async ({ app }) => {
		await app.locator('.mic-btn:visible').click({ button: 'right' });
		await app.getByRole('menuitemcheckbox', { name: 'Conversation' }).click();
		await expect(talk(app)).toContainText('Listening');
		await engine(app, { type: 'NoSound' });
		const notice = app.getByRole('alert').filter({ hasText: 'The microphone sends no sound' });
		await expect(notice).toBeVisible();

		// A click fails when the notice would get it.
		await talk(app)
			.getByRole('button', { name: 'Listening' })
			.click({ trial: true, timeout: 3000 });
		await app.getByRole('button', { name: 'Turn the conversation off' }).click({ timeout: 3000 });
		await expect(talk(app)).toBeHidden();
		await expect(notice).toBeVisible();
	});
});
