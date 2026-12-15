import {
	REMOTE,
	seed,
	sendChat,
	useScenario,
	role,
	shown,
	textShown,
	llmRequests,
	hover
} from '../helpers.mjs';

/** Make a notebook from the Notebooks tab, and wait for it to open. */
async function newNotebook(title) {
	await (await role('tab', 'Notebooks')).click();
	await (await role('button', '+ New')).click();
	const name = await shown(() => $$('input[aria-label="New notebook title"]'));
	await name.setValue(title);
	await browser.keys('Enter');
	const open = await shown(() => $$('input[aria-label="Notebook title"]'));
	await browser.waitUntil(async () => (await open.getValue()) === title, {
		timeoutMsg: `the notebook ${title} never opened`
	});
}

/** The open notebook's title box, once it says `title`. */
async function notebookOpen(title) {
	const open = await shown(() => $$('input[aria-label="Notebook title"]'));
	await browser.waitUntil(async () => (await open.getValue()) === title, {
		timeoutMsg: `the notebook ${title} never opened`
	});
}

/**
 * The open notebook links to `href`. Not "shown": a wide table's last column
 * sits clipped past the card's edge with some fonts (CI's), so WebDriver
 * can't call it displayed.
 */
async function hasLink(href) {
	await browser.waitUntil(async () => (await $$(`.notebooks a[href="${href}"]`).length) > 0, {
		timeoutMsg: `the notebook never linked to ${href}`
	});
}

/** Notebook chat and saving a Chat table run their turns in haruspex-core. */
describe('notebooks and the model', () => {
	it("a notebook's chat adds a table through the notebook tools", async () => {
		await useScenario('notebook-chat');
		await seed(REMOTE);
		await newNotebook('Speakers');

		const box = await shown(() =>
			$$('[aria-label="Notebook chat"] textarea[aria-label="Message"]')
		);
		await box.setValue('make a speakers table');
		await browser.keys('Enter');

		await textShown('I added a table of two speakers to the notebook.', 30_000);
		await role('button', 'Soundcore Motion 300');
		await hasLink('https://example.com/b');

		// The turn had the notebook's tools, was told which notebook it is in,
		// and works in the notebook's scratch folder.
		const [first] = await llmRequests();
		const system = first.messages[0].content;
		expect(system).toContain('You are working in the user\'s notebook "Speakers"');
		expect(system).toContain("this notebook's scratch folder");
		expect(first.tools.map((t) => t.function.name)).toContain('notebook_table_rows');
	});

	it('a table in a Chat answer saves to a new notebook', async () => {
		await useScenario('chat-table');
		await seed(REMOTE);
		await sendChat('two speakers please');
		const table = await shown(() => $$('.md-table'), 30_000);
		await browser.waitUntil(async () => (await table.getText()).includes('JBL Flip 6'), {
			timeoutMsg: 'the answer never showed its table'
		});

		await hover(table, '.md-table .table-save');
		await (await shown(() => table.$$('button.table-save'))).click();
		await (await role('button', '+ New notebook…')).click();
		const name = await shown(() => $$('[role="dialog"] input[aria-label="New notebook title"]'));
		await name.setValue('Speakers');
		await browser.keys('Enter');
		const toast = await shown(
			() => $$(`//*[contains(@class, 'toast') and contains(., 'Added to Speakers')]`),
			30_000
		);
		await (await shown(() => toast.$$('button=Open'))).click();

		await notebookOpen('Speakers');
		await role('button', 'Soundcore Motion 300');
		await hasLink('https://example.com/b');
		// The currency sign's spacing follows the locale (CI's has "$ 79.99").
		await textShown('79.99');
	});
});
