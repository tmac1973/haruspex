/** Going from tab to tab in a browser on Remote control or a server. */
import { test, expect, callsOf } from './fixtures';

test.use({ runs: 'browser' });

test('a notebook that a chat makes shows in Notebooks without a reload', async ({ app }) => {
	const notebooks = app.getByRole('tab', { name: 'Notebooks' });
	await notebooks.click();
	await expect(app.getByRole('button', { name: '+ New' })).toBeVisible();
	await expect.poll(() => callsOf(app, 'notebook_list')).not.toHaveLength(0);
	await app.getByRole('tab', { name: 'Chat', exact: true }).click();

	// The turn's `notebook_create` runs in core, which tells every page.
	await app.evaluate(() => {
		const at = Date.now();
		window.__e2e!.mock('notebook_list', [
			{
				id: 'made-by-chat',
				title: 'Trip to Crete',
				pinned: false,
				tags: [],
				card_count: 0,
				created_at: at,
				updated_at: at,
				deleted_at: null,
				links_checked_at: null
			}
		]);
		window.__e2e!.tell({ type: 'notebookChanged', notebook_id: 'made-by-chat', card_ids: [] });
	});
	await notebooks.click();
	await expect(app.getByText('Trip to Crete')).toBeVisible();
});

test('text typed in Chat is still there after a look at another tab', async ({ app }) => {
	const chat = app.getByRole('tab', { name: 'Chat', exact: true });
	const box = app.locator('.input-row textarea');
	await chat.click();
	await box.fill('What should I pack for');
	await app.getByRole('tab', { name: 'Notebooks' }).click();
	await expect(box).toBeHidden();
	await chat.click();
	await expect(box).toHaveValue('What should I pack for');
});
