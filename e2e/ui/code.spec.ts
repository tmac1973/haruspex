import { test, expect } from './fixtures';

test.use({
	settings: { codeLastRoot: '/e2e/project' },
	// The Code tab is hidden on Windows, and Playwright's desktop Chrome says
	// it is Windows.
	userAgent: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome'
});

test('the branch control switches branch, and waits while there are changes', async ({ app }) => {
	await app.getByRole('tab', { name: 'Code' }).click();
	await app.getByRole('button', { name: 'New session' }).first().click();
	await app.getByRole('button', { name: 'Start session' }).click();

	await app.getByRole('button', { name: /^Branch main/ }).click();
	const menu = app.getByTestId('branch-menu');
	await menu.getByRole('menuitem', { name: 'feature' }).click();
	await expect(app.getByRole('button', { name: /^Branch feature/ })).toBeVisible();

	// Uncommitted changes: the ● shows, and switching says why it can't.
	await app.evaluate(() =>
		window.__e2e!.mock('code_git_status', {
			repo_root: '/e2e/project',
			branch: 'feature',
			head: 'abc1234',
			changed: 2,
			untracked: 0,
			linked_worktree: false
		})
	);
	await app.getByRole('button', { name: /^Branch feature/ }).click();
	await expect(app.getByTestId('dirty-marker')).toBeVisible();
	await expect(menu).toContainText('commit or stash first');
	await expect(menu.getByRole('menuitem', { name: 'main' })).toBeDisabled();
});

test('a new project is made by name in the projects folder, and a session opens in it', async ({
	app
}) => {
	await app.getByRole('tab', { name: 'Code' }).click();
	await app.getByRole('button', { name: 'New session' }).first().click();
	await app.getByText('New project', { exact: true }).click();
	const start = app.getByRole('button', { name: 'Start session' });
	await expect(start).toBeDisabled();
	await app.evaluate(() => window.__e2e!.mock('plugin:dialog|open', '/e2e/projects'));
	await app.evaluate(() =>
		window.__e2e!.mock('code_resolve_folder', { root: '/e2e/projects', wslDistro: null })
	);
	await app.getByRole('button', { name: 'Choose projects folder…' }).click();
	const name = app.getByRole('textbox', { name: 'Project name' });
	await expect(name).toBeFocused();
	await name.fill('game');
	await expect(app.getByText('/e2e/projects/game')).toBeVisible();
	await name.press('Enter');
	await expect(app.getByRole('tab', { name: /^game/ })).toBeVisible();

	// The next one starts from the same side and folder.
	await app.getByRole('button', { name: 'New session' }).first().click();
	await expect(name).toBeFocused();
	await expect(app.getByText('/e2e/projects/', { exact: true })).toBeVisible();
});

test.describe('with App Toolchest connected', () => {
	test.use({
		settings: {
			codeLastRoot: '/e2e/project',
			codeProjectsFolder: '/e2e/projects',
			codeNewSessionMode: 'new',
			integrations: {
				mcp: {
					servers: [
						{
							id: 'mcp-at',
							label: 'App Toolchest',
							enabled: true,
							addonProjects: [],
							source: {
								kind: 'remote',
								url: 'http://localhost:8080/mcp',
								entryId: 'app-toolchest'
							},
							secrets: {},
							toolEnabled: {},
							proxyUse: 'auto',
							setupComplete: true,
							access: { chat: false, code: true, shell: false }
						}
					]
				}
			}
		}
	});

	test('the dialog keeps one size whatever is picked', async ({ app }) => {
		await app.getByRole('tab', { name: 'Code' }).click();
		await app.evaluate(() =>
			window.__e2e!.mock('deploy_templates', [
				{
					id: 'static',
					title: 'Static',
					description:
						'Vite + TypeScript frontend with no backend, served by Caddy. For games, tools and pages that store nothing on the server.',
					supports_empty: true
				}
			])
		);
		await app.getByRole('button', { name: 'New session' }).first().click();
		const dialog = app.getByRole('dialog');
		const content = dialog.locator('.content');
		const first = await dialog.boundingBox();
		const same = async (what: string) => {
			expect(await dialog.boundingBox(), what).toEqual(first);
			const hidden = await content.evaluate((e) => e.scrollHeight - e.clientHeight);
			expect(hidden, `${what}: nothing to scroll`).toBe(0);
		};
		await same('new project');
		await dialog.getByRole('textbox', { name: 'Project name' }).fill('game');
		await dialog.getByText('App Toolchest', { exact: true }).click();
		const name = dialog.getByRole('textbox', { name: 'App name' });
		await expect(name).toBeVisible();
		await same('App Toolchest');
		await name.fill('My_Game');
		await expect(dialog.getByText(/Use lowercase letters/)).toBeVisible();
		await same('a name that will not do');
		await name.fill('game');
		await app.evaluate(() =>
			window.__e2e!.mock('deploy_provision_start', {
				outcome: 'failed',
				step: 'connect',
				error: "App Toolchest doesn't answer. Check that it is running.",
				appMade: true,
				root: null,
				wslDistro: null,
				target: null
			})
		);
		await dialog.getByRole('button', { name: 'Start session' }).click();
		await expect(dialog.getByRole('alert')).toContainText('was created');
		await same('a failure');
		await app.evaluate(() => window.__e2e!.mock('deploy_provision_retry', new Promise(() => {})));
		await dialog.getByRole('button', { name: 'Retry' }).click();
		await expect(dialog.getByTestId('deploy-step-connect')).toBeVisible();
		await same('under way');
		await dialog.getByRole('button', { name: 'Close' }).click();
		await app.getByRole('button', { name: /^Stop/ }).last().click();

		await app.getByRole('button', { name: 'New session' }).first().click();
		await dialog.getByText('Open your app', { exact: true }).click();
		await dialog.getByRole('combobox', { name: 'App' }).selectOption('notes');
		await expect(dialog.getByRole('textbox', { name: 'Project name' })).toHaveValue('notes');
		await same('an app to open');
		await dialog.getByRole('button', { name: 'Close' }).click();

		await app.getByRole('button', { name: 'New session' }).first().click();
		await dialog.getByText('Existing folder', { exact: true }).click();
		await expect(dialog.getByText('Work in a new worktree')).toBeVisible();
		await same('existing folder');
		const look = (over: object) =>
			app.evaluate(
				(o) =>
					window.__e2e!.mock('deploy_folder', {
						repository: true,
						target: null,
						remote: null,
						branch: 'trunk',
						defaultBranch: null,
						branches: ['next', 'trunk'],
						...o
					}),
				over
			);
		await look({});
		await dialog.getByText('New project', { exact: true }).click();
		await dialog.getByText('Existing folder', { exact: true }).click();
		await dialog.getByText('App Toolchest', { exact: true }).click();
		await expect(dialog.getByRole('combobox', { name: 'Branch' })).toHaveValue('trunk');
		await same('existing folder on App Toolchest');
		await name.fill('My_Site');
		await same('existing folder with a name that will not do');
		await look({ repository: false, branches: [] });
		await dialog.getByText('New project', { exact: true }).click();
		await dialog.getByText('Existing folder', { exact: true }).click();
		await expect(dialog.getByRole('button', { name: /Create a git repository/ })).toBeVisible();
		await same('a folder without git');
	});

	test('an open session gets an app from its header', async ({ app }) => {
		await app.getByRole('tab', { name: 'Code' }).click();
		await app.getByRole('button', { name: 'New session' }).first().click();
		const start = app.getByRole('dialog');
		await start.getByText('Existing folder', { exact: true }).click();
		await start.getByRole('button', { name: 'Start session' }).click();
		await app.getByTestId('deploy-add').click();
		const dialog = app.getByRole('dialog', { name: /^Deploy / });
		await expect(dialog.getByRole('textbox', { name: 'App name' })).toHaveValue('project');
		await expect(dialog.getByText('Nowhere', { exact: true })).toBeHidden();
		const size = await dialog.boundingBox();
		await app.evaluate(() =>
			window.__e2e!.mock('deploy_provision_start', {
				outcome: 'done',
				step: null,
				error: null,
				appMade: true,
				root: '/e2e/project',
				wslDistro: null,
				target: null
			})
		);
		expect(await dialog.boundingBox()).toEqual(size);
		await dialog.getByRole('button', { name: 'Connect' }).click();
		await expect(dialog).toBeHidden();
		await expect(app.getByRole('textbox').last()).toHaveValue(/^Prepare this project/);
	});

	test('the header shows the app and publishes its preview', async ({ app }) => {
		await app.getByRole('tab', { name: 'Code' }).click();
		const commit = (c: string, subject: string) => ({ id: c.repeat(40), subject });
		const state = {
			target: {
				id: 't1',
				repoDir: '/e2e/project/.git',
				wslDistro: null,
				serverId: 'mcp-at',
				app: 'tip-calculator',
				gitUrl: 'http://localhost:8080/git/tip-calculator.git',
				template: 'static',
				branch: 'main',
				previewUrl: 'http://tip-calculator-preview.localhost:8000',
				liveUrl: 'http://tip-calculator.localhost:8000'
			},
			appPage: 'http://localhost:8080/apps/tip-calculator',
			problem: null,
			detail: null,
			sync: 'synced',
			preview: commit('a', 'Round the total up'),
			live: commit('b', 'First version'),
			unpushed: 1,
			uncommitted: 2
		};
		await app.evaluate((s) => window.__e2e!.mock('deploy_state', s), state);
		await app.getByRole('button', { name: 'New session' }).first().click();
		const start = app.getByRole('dialog');
		await start.getByText('Existing folder', { exact: true }).click();
		await start.getByRole('button', { name: 'Start session' }).click();

		const chip = app.getByTestId('deploy-chip');
		await expect(chip).toHaveAttribute('data-state', 'ahead');
		await chip.click();
		await expect(app.getByTestId('deploy-menu')).toBeInViewport({ ratio: 1 });
		await app.keyboard.press('Escape');

		await app.evaluate(() =>
			window.__e2e!.mock('deploy_publish', {
				outcome: 'failed',
				error: 'The build failed.',
				logTail: 'src/main.ts(3,1): error TS2304'
			})
		);
		await app.getByTestId('deploy-publish').click();
		const dialog = app.getByRole('dialog', { name: 'Publish tip-calculator' });
		await expect(dialog).toContainText('Round the total up');
		await expect(dialog.getByTestId('publish-left-out')).toContainText('1 commit on main');
		const size = await dialog.boundingBox();
		await dialog.getByRole('button', { name: 'Publish', exact: true }).click();
		await expect(dialog.getByRole('alert')).toContainText('The build failed.');
		expect(await dialog.boundingBox()).toEqual(size);
		await dialog.getByRole('button', { name: 'Ask the agent to fix it' }).click();
		await expect(dialog).toBeHidden();
		await expect(app.getByRole('textbox').last()).toHaveValue(/TS2304/);
	});

	test('the project is pushed from the header, without its secrets', async ({ app }) => {
		await app.getByRole('tab', { name: 'Code' }).click();
		const commit = (c: string, subject: string) => ({ id: c.repeat(40), subject });
		const state = {
			target: {
				id: 't1',
				repoDir: '/e2e/project/.git',
				wslDistro: null,
				serverId: 'mcp-at',
				app: 'tip-calculator',
				gitUrl: 'http://localhost:8080/git/tip-calculator.git',
				template: 'static',
				branch: 'main',
				previewUrl: 'http://tip-calculator-preview.localhost:8000',
				liveUrl: null
			},
			appPage: null,
			problem: null,
			detail: null,
			sync: 'synced',
			preview: commit('a', 'First version'),
			live: null,
			unpushed: 1,
			uncommitted: 2
		};
		await app.evaluate((s) => {
			window.__e2e!.mock('deploy_state', s);
			window.__e2e!.mock('deploy_changes', {
				files: [
					{ path: '.env', refused: 'looks like a secret' },
					{ path: 'src/main.ts', refused: null }
				],
				blocked: null
			});
			window.__e2e!.mock('deploy_push', {
				outcome: 'failed',
				commit: { id: 'c'.repeat(40), subject: 'Round up' },
				new: true,
				question: null,
				error: 'npm ci failed',
				logTail: 'npm error code E404'
			});
		}, state);
		await app.getByRole('button', { name: 'New session' }).first().click();
		const start = app.getByRole('dialog');
		await start.getByText('Existing folder', { exact: true }).click();
		await start.getByRole('button', { name: 'Start session' }).click();

		const openPush = async () => {
			await app.getByTestId('deploy-chip').click();
			await app.getByRole('menuitem', { name: 'Push…' }).click();
		};
		await openPush();
		const dialog = app.getByRole('dialog', { name: 'Push tip-calculator' });
		await expect(dialog.getByRole('checkbox', { name: /\.env/ })).toBeDisabled();
		await expect(dialog.getByTestId('push-commits')).toContainText('1 commit on main');
		const size = await dialog.boundingBox();
		await dialog.getByRole('textbox', { name: 'Commit message' }).fill('Round up');
		await dialog.getByRole('button', { name: 'Push', exact: true }).click();
		await expect(dialog.getByRole('alert')).toContainText('npm ci failed');
		expect(await dialog.boundingBox()).toEqual(size);
		await dialog.getByRole('button', { name: 'Ask the agent to fix it' }).click();
		await expect(app.getByRole('textbox').last()).toHaveValue(/E404/);

		// Nothing left: no Push in the menu.
		const done = { ...state, unpushed: 0, uncommitted: 0 };
		await app.evaluate((s) => window.__e2e!.mock('deploy_state', s), done);
		await app.getByTestId('deploy-chip').click();
		await expect(app.getByRole('menuitem', { name: 'Push…' })).toBeHidden();
	});

	test('a new project becomes an app, and a session opens in it', async ({ app }) => {
		await app.getByRole('tab', { name: 'Code' }).click();
		await app.getByRole('button', { name: 'New session' }).first().click();
		const dialog = app.getByRole('dialog');
		await dialog.getByRole('textbox', { name: 'Project name' }).fill('My Game');
		await dialog.getByText('App Toolchest', { exact: true }).click();
		await expect(dialog.getByRole('textbox', { name: 'App name' })).toHaveValue('my-game');
		await dialog.getByRole('combobox', { name: 'Template' }).selectOption('Static');

		// The name is taken, which the server says.
		const failed = {
			outcome: 'failed',
			step: 'create',
			error: 'The name my-game is taken.',
			appMade: false,
			root: null,
			wslDistro: null,
			target: null
		};
		await app.evaluate((a) => window.__e2e!.mock('deploy_provision_start', a), failed);
		await dialog.getByRole('button', { name: 'Start session' }).click();
		await expect(dialog.getByRole('alert')).toContainText('is taken');
		await dialog.getByRole('textbox', { name: 'App name' }).fill('my-game-2');

		// While it is made, closing asks first.
		await app.evaluate(() => {
			window.__e2e!.mock(
				'deploy_provision_start',
				new Promise((r) => Object.assign(window, { finish: r }))
			);
		});
		await dialog.getByRole('button', { name: 'Retry' }).click();
		await expect(dialog.getByTestId('deploy-step-create')).toBeVisible();
		await expect(dialog.getByRole('textbox', { name: 'App name' })).toBeHidden();
		await app.keyboard.press('Escape');
		await app.getByRole('button', { name: /^Keep going/ }).click();
		await app.evaluate((a) => (window as unknown as { finish: (v: unknown) => void }).finish(a), {
			...failed,
			outcome: 'done',
			step: null,
			error: null,
			appMade: true,
			root: '/e2e/projects/My Game'
		});
		await expect(app.getByRole('tab', { name: /^My Game/ })).toBeVisible();
		await expect(dialog).toBeHidden();
	});
});

test('a session whose folder is gone says so, and can be pointed at another', async ({ app }) => {
	await app.getByRole('tab', { name: 'Code' }).click();
	await app.getByRole('button', { name: 'New session' }).first().click();
	await app.getByRole('button', { name: 'Start session' }).click();
	const input = app.getByRole('textbox', { name: 'Message' });
	await expect(input).toBeEnabled();

	// The folder goes while the app is in the background; coming back looks again.
	await app.evaluate(() => {
		window.__e2e!.mock('code_folder_exists', false);
		window.dispatchEvent(new Event('focus'));
	});
	const banner = app.getByRole('alert').filter({ hasText: 'Folder not found' });
	await expect(banner).toContainText('Folder not found: /e2e/project');
	await expect(input).toBeDisabled();
	await expect(input).toHaveAttribute('placeholder', 'Folder not found: /e2e/project');
	await expect(banner.getByRole('button', { name: /create/i })).toHaveCount(0);

	// Choose folder… asks, then the session works in the new one.
	await app.evaluate(() => {
		window.__e2e!.mock('code_folder_exists', true);
		window.__e2e!.mock('plugin:dialog|open', '/e2e/elsewhere');
	});
	await banner.getByRole('button', { name: 'Choose folder…' }).click();
	await expect(app.getByText('Use this folder?')).toBeVisible();
	await app.getByRole('button', { name: 'Use folder' }).click();
	await expect(banner).toHaveCount(0);
	await expect(input).toBeEnabled();
	expect(
		await app.evaluate(
			() => window.__e2e!.calls.find((c) => c.cmd === 'code_session_set_root')?.args
		)
	).toMatchObject({ root: '/e2e/elsewhere' });
});

test('many sessions stay inside the window, and each can be reached', async ({ app }) => {
	await app.getByRole('tab', { name: 'Code' }).click();
	for (let i = 0; i < 24; i++) {
		await app.getByRole('button', { name: 'New session' }).first().click();
		await app.getByRole('button', { name: 'Start session' }).click();
	}
	const strip = app.getByRole('tablist', { name: 'Code sessions' });
	const tabs = strip.getByRole('tab');
	await expect(tabs).toHaveCount(24);

	// The strip and its New session button fit the window.
	const width = await app.evaluate(() => window.innerWidth);
	const box = await strip.boundingBox();
	expect(box!.x + box!.width).toBeLessThanOrEqual(width);
	const add = await app.getByRole('button', { name: 'New session' }).last().boundingBox();
	expect(add!.x + add!.width).toBeLessThanOrEqual(width);

	// The newest tab is active and scrolled into view.
	await expect(tabs.last()).toHaveAttribute('aria-selected', 'true');
	await expect(tabs.last()).toBeInViewport();

	// The first is reached with the mouse, and comes back into view.
	await tabs.first().click();
	await expect(tabs.first()).toHaveAttribute('aria-selected', 'true');
	await expect(tabs.first()).toBeInViewport();

	// And with the keyboard: → walks the tabs, End jumps to the last, Enter opens it.
	await app.keyboard.press('ArrowRight');
	await expect(tabs.nth(1)).toBeFocused();
	await app.keyboard.press('End');
	await expect(tabs.last()).toBeFocused();
	await app.keyboard.press('Enter');
	await expect(tabs.last()).toHaveAttribute('aria-selected', 'true');
	await expect(tabs.last()).toBeInViewport();
});

test('Select deletes several sessions at once', async ({ app }) => {
	await app.getByRole('tab', { name: 'Code' }).click();
	for (let i = 0; i < 3; i++) {
		await app.getByRole('button', { name: 'New session' }).first().click();
		await app.getByRole('button', { name: 'Start session' }).click();
	}
	const list = app.getByRole('complementary', { name: 'Code sessions' });
	await list.getByRole('button', { name: 'Select' }).click();
	const boxes = list.getByRole('checkbox');
	await expect(boxes).toHaveCount(3);
	await boxes.first().click();
	await boxes.last().click({ modifiers: ['Shift'] });
	await list.getByRole('button', { name: 'Delete 3' }).click();
	await app.getByRole('dialog').getByRole('button', { name: 'Delete', exact: true }).click();

	await expect(list.getByRole('checkbox')).toHaveCount(0);
	const deleted = await app.evaluate(
		() => window.__e2e!.calls.filter((c) => c.cmd === 'code_session_delete').length
	);
	expect(deleted).toBe(3);
});
