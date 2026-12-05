import { test, expect } from './fixtures';
import type { Page } from '@playwright/test';

/** An account that may send, so Email is offered. */
test.use({
	settings: {
		integrations: {
			email: {
				accounts: [
					{
						id: 'a1',
						label: 'Work',
						enabled: true,
						sendEnabled: true,
						provider: 'custom',
						emailAddress: 'me@example.com',
						password: '',
						passwordRef: 'email:a1',
						imapHost: 'imap.example.com',
						imapPort: 993,
						imapTls: 'implicit',
						smtpHost: 'smtp.example.com',
						smtpPort: 465,
						smtpTls: 'implicit'
					}
				]
			}
		}
	}
});

/** The arguments of each call to `cmd` so far. */
function callsTo(app: Page, cmd: string) {
	return app.evaluate(
		(cmd) => (window.__e2e?.calls ?? []).filter((c) => c.cmd === cmd).map((c) => c.args),
		cmd
	);
}

test('a notebook can go with a PDF of itself attached', async ({ app }) => {
	await app.getByRole('tab', { name: 'Notebooks' }).click();
	await app.getByRole('button', { name: '+ New' }).click();
	const name = app.getByLabel('New notebook title');
	await name.fill('Trip');
	await name.press('Enter');
	await expect(app.getByLabel('Notebook title')).toHaveValue('Trip');

	await app.getByRole('button', { name: 'Notebook options' }).click();
	await app.getByRole('menuitem', { name: 'Email…' }).click();
	const dialog = app.getByRole('dialog');
	await dialog.getByRole('combobox', { name: 'To' }).fill('sam@example.com');
	await dialog.getByLabel('Attach as PDF').check();
	await dialog.getByRole('button', { name: 'Send' }).click();

	await expect.poll(() => callsTo(app, 'email_send')).toHaveLength(1);
	const [send] = (await callsTo(app, 'email_send')) as {
		message: { subject: string; parts: { id: string }[] };
	}[];
	expect(send.message.subject).toBe('Trip');
	expect(send.message.parts).toHaveLength(1);
	const staged = (await callsTo(app, 'email_part_stage')).length;
	expect(staged).toBe(1);
});

test('a notebook prints, and its menu offers Email', async ({ app }) => {
	await app.getByRole('tab', { name: 'Notebooks' }).click();
	await app.getByRole('button', { name: '+ New' }).click();
	const name = app.getByLabel('New notebook title');
	await name.fill('Trip');
	await name.press('Enter');
	await expect(app.getByLabel('Notebook title')).toHaveValue('Trip');

	await app.getByRole('button', { name: 'Notebook options' }).click();
	await expect(app.getByRole('menuitem', { name: 'Email…' })).toBeVisible();
	await app.getByRole('menuitem', { name: 'Print…' }).click();
	await expect.poll(() => callsTo(app, 'print_open')).toHaveLength(1);
	const [doc] = (await callsTo(app, 'print_open')) as { doc: { title: string; html: string } }[];
	expect(doc.doc.title).toBe('Trip');
	expect(doc.doc.html).toContain('<h1>Trip</h1>');
});
