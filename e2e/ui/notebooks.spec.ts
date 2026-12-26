import type { Page } from '@playwright/test';
import { test, expect, callsOf, emit } from './fixtures';

async function newNotebook(app: Page, title: string) {
	await app.getByRole('tab', { name: 'Notebooks' }).click();
	await app.getByRole('button', { name: '+ New' }).click();
	const name = app.getByLabel('New notebook title');
	await name.fill(title);
	await name.press('Enter');
	await expect(app.getByLabel('Notebook title')).toHaveValue(title);
}

test('a notebook takes a table and a checklist typed into by hand', async ({ app }) => {
	await newNotebook(app, 'Groceries');

	await app.getByRole('button', { name: '+ Add card' }).click();
	await app.getByRole('menuitem', { name: 'Table' }).click();
	await app.getByRole('cell').first().getByRole('button').click();
	const cell = app.getByLabel('Name', { exact: true });
	await cell.fill('Apples');
	await cell.press('Enter');
	await expect(app.getByRole('button', { name: 'Apples' })).toBeVisible();

	await app.getByRole('button', { name: '+ Add card' }).click();
	await app.getByRole('menuitem', { name: 'Checklist' }).click();
	const item = app.getByLabel('Item').first();
	await item.fill('Bread');
	await item.press('Enter');
	await expect(app.getByLabel('Item')).toHaveCount(2);
	await expect(app.getByText('0 of 2 done')).toBeVisible();
});

test('search finds a card and opens its notebook', async ({ app }) => {
	await newNotebook(app, 'Trips');
	await app.getByRole('button', { name: '+ Add card' }).click();
	await app.getByRole('menuitem', { name: 'Text' }).click();
	await app.getByRole('button', { name: 'Write something…' }).click();
	await app.keyboard.type('Pack the snorkel for Crete');
	await app.keyboard.press('Escape');
	await expect(app.getByText('Pack the snorkel for Crete')).toBeVisible();

	await newNotebook(app, 'Other');
	await app.getByLabel('Search notebooks').fill('snorkel');
	await app.getByRole('list', { name: 'Search results' }).getByRole('button').first().click();
	await expect(app.getByLabel('Notebook title')).toHaveValue('Trips');
});

test.describe('in the window a first start opens', () => {
	test.use({ viewport: { width: 800, height: 600 } });

	test('the chat panel leaves the notebook room to read', async ({ app }) => {
		await newNotebook(app, 'Groceries');
		await expect(app.getByRole('complementary', { name: 'Notebook chat' })).toBeVisible();
		const notebook = app.locator('.view', { has: app.getByLabel('Notebook title') });
		const view = await notebook.boundingBox();
		expect(view?.width ?? 0).toBeGreaterThan(280);
	});
});

test('a chart card draws its table and redraws when a cell changes', async ({ app }) => {
	await newNotebook(app, 'Tasks');

	await app.getByRole('button', { name: '+ Add card' }).click();
	await app.getByRole('menuitem', { name: 'Table' }).click();
	await app.getByRole('cell').first().getByRole('button').click();
	await app.getByLabel('Name', { exact: true }).fill('Write');
	await app.getByLabel('Name', { exact: true }).press('Tab');
	await app.getByLabel('Notes', { exact: true }).fill('done');
	await app.getByLabel('Notes', { exact: true }).press('Enter');
	await app.getByRole('button', { name: '+ Row' }).click();
	await expect(app.getByText('2 rows')).toBeVisible();

	// A count of rows per note: one bar, and the row with no note left out.
	await app.getByRole('button', { name: '+ Add card' }).click();
	await app.getByRole('menuitem', { name: 'Chart' }).click();
	await app.getByLabel('Labels').selectOption({ label: 'Notes' });
	await expect(app.getByLabel('Summary')).toHaveValue('count');
	await app.getByRole('button', { name: 'Done', exact: true }).click();

	const bars = app.locator('svg[role="img"] path[data-tip]');
	await expect(bars).toHaveCount(1);
	await expect(app.getByText('1 row skipped')).toBeVisible();

	// Give the second row a note: the chart redraws with no click.
	await app.getByRole('row').nth(2).getByRole('button').first().click();
	await app.getByLabel('Name', { exact: true }).press('Tab');
	await app.getByLabel('Notes', { exact: true }).fill('todo');
	await app.getByLabel('Notes', { exact: true }).press('Enter');
	await expect(bars).toHaveCount(2);
	await expect(app.getByText('1 row skipped')).toBeHidden();
});

/** What the page asked notebooks' agents. */
const sent = async (app: Page) =>
	(await callsOf(app, 'notebook_chat_send')).map((a) => a.content as string);
const panel = (app: Page) => app.getByRole('complementary', { name: 'Notebook chat' });
const phrase = (app: Page, seq: number, text: string) =>
	emit(app, 'voice://listen', { type: 'Phrase', session: 1, seq, text });

/** Hold F2 as long as it takes to say something. */
async function pushToTalk(app: Page) {
	const before = (await callsOf(app, 'start_recording')).length;
	await app.keyboard.down('F2');
	await expect.poll(async () => (await callsOf(app, 'start_recording')).length).toBe(before + 1);
	await app.keyboard.up('F2');
}

test('the notebook chat has a mic, and F2 sends what was said', async ({ app }) => {
	await newNotebook(app, 'Trip');
	const mic = panel(app).locator('.mic-btn');
	await expect(mic).toBeVisible();
	await mic.click({ button: 'right' });
	await expect(app.getByRole('menuitemcheckbox')).toHaveText([
		'Constant listening',
		'Conversation'
	]);
	await app.keyboard.press('Escape');

	// The key works with the panel hidden: it opens it.
	await panel(app).getByRole('button', { name: 'Hide the chat' }).click();
	await expect(panel(app)).toBeHidden();
	await pushToTalk(app);
	await expect(panel(app)).toBeVisible();
	await expect.poll(() => sent(app)).toEqual(['Add a table of hotels.']);
	await expect(panel(app).getByText('Add a table of hotels.')).toBeVisible();

	// Said while the agent works, it goes to the running turn.
	await pushToTalk(app);
	await expect.poll(async () => (await callsOf(app, 'chat_steer_turn')).length).toBe(1);
	expect(await callsOf(app, 'chat_steer_turn')).toEqual([
		{
			conversationId: expect.stringMatching(/^notebook-/),
			message: 'Add a table of hotels.'
		}
	]);
	expect(await sent(app)).toHaveLength(1);
});

test('F3 reads the notebook chat’s last answer, also while its panel is hidden', async ({
	app
}) => {
	await app.getByRole('tab', { name: 'Notebooks' }).click();
	await app.evaluate(() => {
		const row = { tool_calls: null, tool_call_id: null, created_at: 0 };
		window.__e2e!.mock('db_get_conversation', {
			id: 'c',
			title: '',
			created_at: 0,
			updated_at: 0,
			messages: [
				{ ...row, id: 1, role: 'user', content: 'What is booked?' },
				{ ...row, id: 2, role: 'assistant', content: 'Two hotels are booked.' }
			]
		});
	});
	await newNotebook(app, 'Trip');
	await panel(app).getByRole('button', { name: 'Hide the chat' }).click();
	await app.keyboard.press('F3');
	await expect
		.poll(async () => (await callsOf(app, 'tts_synthesize_and_play')).map((a) => a.text))
		.toEqual(['Two hotels are booked.']);
});

test('Shift+F2 dictates into the notebook chat until another notebook opens', async ({ app }) => {
	await newNotebook(app, 'Work');
	await newNotebook(app, 'Trip');
	await panel(app).getByRole('button', { name: 'Hide the chat' }).click();
	await app.keyboard.press('Shift+F2');
	const mic = panel(app).locator('.mic-btn');
	await expect(mic).toHaveClass(/listening/);
	await phrase(app, 1, 'Make a packing list.');
	await expect(panel(app).getByLabel('Message')).toHaveValue('Make a packing list.');
	expect(await sent(app)).toEqual([]);
	await phrase(app, 2, 'Send it.');
	await expect.poll(() => sent(app)).toEqual(['Make a packing list.']);
	await expect(mic).toHaveClass(/listening/);

	await app.getByRole('button', { name: /^Work/ }).first().click();
	await expect(app.getByLabel('Notebook title')).toHaveValue('Work');
	await expect(mic).not.toHaveClass(/listening/);
	expect(await callsOf(app, 'voice_listen_stop')).toHaveLength(1);
});

test('the voice keys ask for a notebook when none is open', async ({ app }) => {
	await app.getByRole('tab', { name: 'Notebooks' }).click();
	const toast = app.getByText('Open a notebook to talk to its agent');
	for (const key of ['F2', 'Shift+F2']) {
		await app.keyboard.press(key);
		await expect(toast.first()).toBeVisible();
	}
	expect(await callsOf(app, 'start_recording')).toHaveLength(0);
	expect(await callsOf(app, 'voice_listen_start')).toHaveLength(0);
});

test('a conversation in Chat keeps the notebook’s mic and keys off', async ({ app }) => {
	await newNotebook(app, 'Trip');
	await panel(app).getByRole('button', { name: 'Hide the chat' }).click();
	await app.getByRole('tab', { name: 'Chat', exact: true }).click();
	await app.keyboard.press('Control+Shift+F2');
	const sign = app.getByRole('group', { name: 'Conversation' });
	await expect(sign).toContainText('Listening');

	await app.getByRole('tab', { name: 'Notebooks' }).click();
	await app.keyboard.press('F2');
	await app.keyboard.press('Shift+F2');
	await expect(panel(app)).toBeHidden();
	expect(await callsOf(app, 'start_recording')).toHaveLength(0);
	expect(await callsOf(app, 'voice_listen_start')).toHaveLength(0);

	await app.getByRole('button', { name: 'Ask', exact: false }).last().click();
	const mic = panel(app).locator('.mic-btn');
	await expect(mic).toBeDisabled();
	await sign.getByRole('button', { name: 'Turn the conversation off' }).click();
	await expect(sign).toBeHidden();
	await expect(mic).toBeEnabled();
	expect(await callsOf(app, 'start_recording')).toHaveLength(0);
});

test.describe('in a panel 240 px wide', () => {
	test.use({ viewport: { width: 800, height: 600 } });

	test('the box, the mic and Send fit, and so does Stop', async ({ app }) => {
		await newNotebook(app, 'Trip');
		// With its border.
		expect((await panel(app).boundingBox())!.width).toBeLessThanOrEqual(241);

		/** The composer's parts, all inside the panel and none over another. */
		async function expectFit(names: string[]) {
			const outer = (await panel(app).boundingBox())!;
			const parts = [
				panel(app).getByLabel('Message'),
				panel(app).locator('.mic-btn'),
				...names.map((name) => panel(app).getByRole('button', { name, exact: true }))
			];
			const boxes = await Promise.all(parts.map(async (p) => (await p.boundingBox())!));
			expect(boxes[0].width).toBeGreaterThan(110);
			for (const [i, a] of boxes.entries()) {
				expect(a.x).toBeGreaterThanOrEqual(outer.x);
				expect(a.x + a.width).toBeLessThanOrEqual(outer.x + outer.width);
				expect(a.y + a.height).toBeLessThanOrEqual(outer.y + outer.height);
				for (const b of boxes.slice(i + 1)) {
					const apart =
						a.x + a.width <= b.x ||
						b.x + b.width <= a.x ||
						a.y + a.height <= b.y ||
						b.y + b.height <= a.y;
					expect(apart).toBe(true);
				}
			}
		}
		await expectFit(['Send']);
		await panel(app).getByLabel('Message').fill('Organize this');
		await panel(app).getByRole('button', { name: 'Send' }).click();
		await expect(panel(app).getByRole('button', { name: 'Stop' })).toBeVisible();
		await expectFit(['Send', 'Stop']);
	});
});
