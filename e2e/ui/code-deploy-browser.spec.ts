/** What a server's user sees of App Toolchest in a page that stays open. */
import { test, expect } from './fixtures';

const bob = (may_deploy: boolean) => ({
	role: 'owner',
	user_id: 'u2',
	shell: 'off',
	scopes: { read: true, drive: true, approve: true, settings: false, admin: false },
	may_deploy
});

test.use({
	runs: 'browser',
	settings: {
		codeLastRoot: '/e2e/project',
		codeProjectsFolder: '/e2e/projects',
		codeNewSessionMode: 'new'
	},
	session: bob(false),
	userAgent: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome'
});

test('an open page follows what an admin allows', async ({ app }) => {
	const says = (session: object) =>
		app.evaluate((session) => {
			window.__e2eSession = session as Record<string, unknown>;
			window.__e2e!.tell({ type: 'accessChanged' } as never);
		}, session);
	await app.getByRole('tab', { name: 'Code' }).click();
	await app.getByRole('button', { name: 'New session' }).first().click();
	const dialog = app.getByRole('dialog');
	await expect(dialog.getByRole('textbox', { name: 'Project name' })).toBeVisible();
	await expect(dialog.getByText('Deploy to')).toHaveCount(0);

	await says(bob(true));
	await expect(dialog.getByText('Deploy to')).toBeVisible();
	await app.evaluate(() =>
		window.__e2e!.mock('deploy_apps', { apps: ['game', 'notes'], limit: 2, used: 2 })
	);
	await dialog.getByText('App Toolchest', { exact: true }).click();
	await expect(dialog.getByText('You have 2 of 2 apps.')).toBeVisible();
	await dialog.getByText('Open your app', { exact: true }).click();
	await expect(dialog.getByRole('combobox', { name: 'App' })).toBeVisible();

	await says(bob(false));
	await expect(dialog.getByText('Deploy to')).toHaveCount(0);
});
