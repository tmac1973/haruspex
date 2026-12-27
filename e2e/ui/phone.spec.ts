/** Remote control on a phone: what a finger needs is on the screen. */
import type { Locator, Page } from '@playwright/test';
import { test, expect, callsOf, offScreen } from './fixtures';

/** As high as Chrome's address bar on Android. */
const ADDRESS_BAR = 56;

test.use({
	runs: 'browser',
	hasTouch: true,
	isMobile: true,
	viewport: { width: 360, height: 616 },
	settings: { codeLastRoot: '/e2e/project', ownerApiAllowShell: true },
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

/** The buttons in `within` that a finger would miss. */
const tooSmall = (within: Locator) =>
	within.getByRole('button').evaluateAll((buttons) =>
		buttons
			.map((b) => ({
				name: b.getAttribute('aria-label') ?? b.title,
				box: b.getBoundingClientRect()
			}))
			.filter(({ box }) => box.width > 0 && (box.width < 40 || box.height < 40))
			.map(({ name, box }) => `${name}: ${box.width} x ${box.height}`)
	);

test('the buttons under a message are on show and large enough for a finger', async ({ app }) => {
	await tab(app, 'Chat').tap();
	await app.getByPlaceholder(/^Type a message/).fill('How do whales sing?');
	await app.getByRole('button', { name: 'Send', exact: true }).tap();
	await expect.poll(async () => (await callsOf(app, 'chat_send_turn')).length).toBe(1);
	const [sent] = await callsOf(app, 'chat_send_turn');
	const id = (sent as { req: { conversationId: string } }).req.conversationId;
	const saved = { id, title: 'Whales', created_at: 1, updated_at: 1 };
	const message = (n: number, role: string, content: string) => ({
		id: n,
		conversation_id: id,
		role,
		content,
		tool_calls: null,
		tool_call_id: null,
		created_at: 1,
		sort_order: n,
		steps: null
	});
	await app.evaluate(
		({ list, chat, id }) => {
			window.__e2e!.mock('db_list_conversations', list);
			window.__e2e!.mock('db_get_conversation', chat);
			window.__e2e!.tell({ type: 'turnComplete', session_id: id, turn_id: 'turn-1' } as never);
		},
		{
			list: [{ ...saved, unread: false, working_dir: null }],
			chat: {
				...saved,
				messages: [message(1, 'user', 'How do whales sing?'), message(2, 'assistant', 'With air.')]
			},
			id
		}
	);
	await expect(app.getByText('With air.')).toBeVisible();
	const footers = app.locator('.message-footer');
	await expect(footers).toHaveCount(2);
	for (const footer of await footers.all()) {
		await expect(footer).toHaveCSS('opacity', '1');
		expect(await footer.getByRole('button').count()).toBeGreaterThan(0);
		expect(await tooSmall(footer)).toEqual([]);
	}
});

test('the buttons under a message box are large enough for a finger', async ({ app }) => {
	await tab(app, 'Chat').tap();
	const chat = app.locator('.input-row');
	await expect(chat.getByRole('button', { name: 'Print conversation' })).toBeInViewport({
		ratio: 1
	});
	expect(await tooSmall(chat)).toEqual([]);

	await tab(app, 'Code').tap();
	await app.getByRole('button', { name: 'New session', exact: true }).tap();
	await app.getByRole('button', { name: 'Start session' }).tap();
	const code = app.locator('footer.composer').filter({ visible: true });
	await expect(code).toBeVisible();
	expect(await tooSmall(code)).toEqual([]);

	await tab(app, 'Shell').tap();
	await app.getByRole('button', { name: 'Open assistant sidebar' }).tap();
	const shell = app.locator('.composer').filter({ visible: true });
	await expect(shell).toBeVisible();
	expect(await tooSmall(shell)).toEqual([]);

	await newNotebook(app, 'Trip');
	await app.getByTitle('Ask about this notebook').tap();
	const notebook = app.getByRole('complementary', { name: 'Notebook chat' }).locator('.actions');
	await expect(notebook).toBeVisible();
	expect(await tooSmall(notebook)).toEqual([]);
});

test('a picture from the phone goes with a message', async ({ app }) => {
	await tab(app, 'Chat').tap();
	const choosing = app.waitForEvent('filechooser');
	await app.locator('.input-row').getByRole('button', { name: 'Attach pictures' }).tap();
	const chooser = await choosing;
	expect(chooser.isMultiple()).toBe(true);
	await chooser.setFiles({
		name: 'photo.png',
		mimeType: 'image/png',
		buffer: Buffer.from(
			'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==',
			'base64'
		)
	});
	await expect(app.getByRole('img', { name: 'attachment' })).toBeVisible();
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

async function newNotebook(app: Page, title: string) {
	await tab(app, 'Notebooks').tap();
	await app.getByRole('button', { name: 'Show notebooks' }).tap();
	await app.getByRole('button', { name: '+ New' }).tap();
	const name = app.getByLabel('New notebook title');
	await name.fill(title);
	await name.press('Enter');
	await expect(app.getByLabel('Notebook title')).toHaveValue(title);
}

test('a notebook has the screen, and the list opens over it', async ({ app }) => {
	await tab(app, 'Notebooks').tap();
	const search = app.getByRole('searchbox', { name: 'Search notebooks' });
	await expect(search).toBeHidden();
	await app.getByRole('button', { name: 'Show the list' }).tap();
	await expect(search).toBeInViewport({ ratio: 1 });
	await app.getByRole('button', { name: 'Hide notebooks' }).tap();
	await expect(search).toBeHidden();

	await newNotebook(app, 'Trip');
	await expect(search).toBeHidden();
	await app.getByRole('button', { name: '+ Add card' }).tap();
	await app.getByRole('menuitem', { name: 'Checklist' }).tap();
	const card = app.locator('.card');
	await expect(card).toBeInViewport({ ratio: 1 });
	const { width } = (await card.boundingBox())!;
	expect(width).toBeGreaterThan(290);

	// A long item wraps, so all of it can be read.
	const item = card.getByLabel('Item');
	await item.fill('Passports, the printed tickets and the letter from the hotel');
	const cutOff = await item.evaluate(
		(el) => el.scrollWidth > el.clientWidth || el.scrollHeight > el.clientHeight
	);
	expect(cutOff).toBe(false);
	await item.press('Enter');
	await expect(item).toHaveCount(2);
	await expect(item.first()).toHaveValue(/hotel$/);

	await app.getByRole('button', { name: 'Show notebooks' }).tap();
	await expect(search).toBeInViewport({ ratio: 1 });
	expect((await card.boundingBox())!.width).toBe(width);
	await app.getByRole('button', { name: /^Trip/ }).tap();
	await expect(search).toBeHidden();
});

test('a notebook’s chat waits for Ask, and is not kept for a wide window', async ({ app }) => {
	await newNotebook(app, 'Trip');
	await showAddressBar(app);
	const chat = app.getByRole('complementary', { name: 'Notebook chat' });
	await expect(chat).toBeHidden();

	await app.getByTitle('Ask about this notebook').tap();
	const box = chat.getByLabel('Message');
	await expect(box).toBeInViewport({ ratio: 1 });
	expect((await box.boundingBox())!.width).toBeGreaterThan(200);
	await expect(chat.locator('.mic-btn')).toBeInViewport({ ratio: 1 });
	await expect(chat.getByRole('button', { name: 'Send', exact: true })).toBeInViewport({
		ratio: 1
	});

	await chat.getByRole('button', { name: 'Hide the chat' }).tap();
	await expect(chat).toBeHidden();
	const kept = await app.evaluate(() => localStorage.getItem('haruspex.notebookChatOpen'));
	expect(kept).toBeNull();
});

test('a job has the screen, and its list and history open over it', async ({ app }) => {
	const run = { trigger: 'manual', queued_at: 0, started_at: 0, finished_at: 60_000 };
	const answer = {
		...run,
		id: 7,
		job_id: 1,
		status: 'succeeded',
		steps: [
			{
				id: 1,
				run_id: 7,
				ordering: 0,
				prompt_authored: 'Find the weather in Lisbon.',
				prompt_rendered: 'Find the weather in Lisbon.',
				status: 'succeeded',
				output: 'Sunny until Thursday.',
				started_at: 0,
				finished_at: 60_000,
				error: null,
				stats: null
			}
		]
	};
	await tab(app, 'Jobs').tap();
	await app.evaluate((answer) => {
		window.__e2e!.mock('db_list_job_runs', [answer]);
		window.__e2e!.mock('db_get_job_run', answer);
	}, answer);
	await showAddressBar(app);
	const add = app.getByRole('button', { name: '+ New' });
	await expect(add).toBeHidden();
	await app.getByRole('button', { name: 'Show the list' }).tap();
	await expect(add).toBeInViewport({ ratio: 1 });
	await add.tap();
	await expect(add).toBeHidden();

	const name = app.getByPlaceholder('Morning headlines');
	await expect(name).toBeInViewport({ ratio: 1 });
	expect((await name.boundingBox())!.width).toBeGreaterThan(250);
	await name.fill('Weather digest');
	await app.getByRole('button', { name: /^Steps/ }).tap();
	const prompt = app.getByPlaceholder('What should this step do?');
	expect((await prompt.boundingBox())!.width).toBeGreaterThan(220);
	await prompt.fill('Find the weather in Lisbon.');
	const save = app.getByRole('button', { name: 'Save', exact: true });
	await expect(save).toBeInViewport({ ratio: 1 });
	await save.tap();

	// A saved job has a history, and more buttons below it.
	await expect(app.getByRole('button', { name: 'Duplicate' })).toBeInViewport({ ratio: 1 });
	await expect(save).toBeInViewport({ ratio: 1 });
	const row = app.locator('.history .row');
	await expect(row).toBeHidden();
	await app.getByRole('button', { name: 'Show history' }).tap();
	await expect(row).toBeInViewport({ ratio: 1 });
	await row.tap();
	await expect(row).toBeHidden();
	const output = app.getByText('Sunny until Thursday.');
	await expect(output).toBeInViewport({ ratio: 1 });
	expect((await output.boundingBox())!.width).toBeGreaterThan(220);

	await app.getByRole('button', { name: 'Show jobs' }).tap();
	await app.locator('.job-list .row', { hasText: 'Weather digest' }).tap();
	await expect(add).toBeHidden();
	await expect(output).toBeInViewport();
});

test('the shell’s assistant opens over the terminal, and leaves it for a command', async ({
	app
}) => {
	await tab(app, 'Shell').tap();
	await showAddressBar(app);
	const assistant = app.getByRole('complementary', { name: 'LLM troubleshooting assistant' });
	await app.getByRole('button', { name: 'Open assistant sidebar' }).tap();
	const box = assistant.getByRole('textbox');
	await expect(box).toBeInViewport({ ratio: 1 });
	expect((await box.boundingBox())!.width).toBeGreaterThan(250);
	await expect(assistant.locator('.mic-btn')).toBeInViewport({ ratio: 1 });
	await expect(assistant.getByRole('button', { name: 'Send', exact: true })).toBeInViewport({
		ratio: 1
	});
	const terminal = app.locator('.terminal-pane');
	expect((await terminal.boundingBox())!.width).toBeGreaterThan(300);

	// Run on a command in an answer: its output is in the terminal.
	await app.evaluate(() =>
		document.dispatchEvent(new CustomEvent('hsp-shell-run', { detail: 'ls' }))
	);
	await expect.poll(async () => (await callsOf(app, 'shell_write')).length).toBe(1);
	await expect(assistant).toBeHidden();
});

test.describe('one pixel wider than a phone', () => {
	test.use({ viewport: { width: 721, height: 616 } });

	test('the lists are beside the page, with no way to close them', async ({ app }) => {
		await tab(app, 'Notebooks').tap();
		await expect(app.getByRole('searchbox', { name: 'Search notebooks' })).toBeVisible();
		await expect(app.getByRole('button', { name: /^(Show|Hide) / })).toHaveCount(0);
		await tab(app, 'Jobs').tap();
		await expect(app.getByRole('button', { name: '+ New' })).toBeVisible();
		await expect(app.getByRole('button', { name: /^(Show|Hide) / })).toHaveCount(0);
	});
});

test.describe('signed in on a server with users', () => {
	test.use({ session: { role: 'owner', user_id: 'ann-id', shell: 'own' } });

	test('the whole header is on the screen once a turn has used the context', async ({ app }) => {
		await tab(app, 'Chat').tap();
		await app.getByPlaceholder(/^Type a message/).fill('How do whales sing?');
		await app.getByRole('button', { name: 'Send', exact: true }).tap();
		await expect.poll(async () => (await callsOf(app, 'chat_send_turn')).length).toBe(1);
		const [sent] = await callsOf(app, 'chat_send_turn');
		await app.evaluate(
			(session_id) =>
				window.__e2e!.tell({
					type: 'usageUpdate',
					session_id,
					prompt_tokens: 28_400,
					completion_tokens: 900,
					total_tokens: 29_300
				} as never),
			(sent as { req: { conversationId: string } }).req.conversationId
		);
		const used = app.locator('header').getByText('28K / 33K');
		for (const width of [360, 393, 412, 480, 600]) {
			await app.setViewportSize({ width, height: 616 });
			await expect(used).toBeInViewport({ ratio: 1 });
			await expect(app.getByRole('button', { name: 'Sign out' })).toBeInViewport({ ratio: 1 });
			expect(await offScreen(app), `at ${width}px`).toEqual([]);
		}
	});
});
