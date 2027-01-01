import { hook } from '../api.mjs';
import { REMOTE, seed, useScenario, role, shown, textShown } from '../helpers.mjs';

/**
 * A Shell turn runs in haruspex-core; a command it wants to run is put to
 * the window that started the turn.
 */
describe('a detached Shell window', function () {
	before(function () {
		// The Shell tab's detach and the scenario's shell command are Linux-side.
		if (process.platform === 'win32') this.skip();
	});

	it('asks its own command approvals', async () => {
		await useScenario('shell-full-access');
		// A plain bash that reads no history file: the test is about the window, not the shell.
		await seed({
			...REMOTE,
			shellFullAccessDefault: true,
			shellBinary: '/bin/bash',
			shellIncludeHistoryFile: false
		});
		const main = await browser.getWindowHandle();

		await (await role('tab', 'Shell')).click();
		await (await role('button', 'Detach Shell', 'prefix')).click();
		let detached = null;
		await browser.waitUntil(
			async () => {
				detached = (await browser.getWindowHandles()).find((h) => h !== main) ?? null;
				return detached !== null;
			},
			{ timeout: 30_000, timeoutMsg: 'the shell never opened in its own window' }
		);
		await browser.switchToWindow(detached);
		await role('button', 'Full access');

		const input = await shown(() => $$('textarea[placeholder^="Ask the assistant"]'), 30_000);
		await input.setValue('clean the build');
		await browser.keys('Enter');

		await textShown('Run this command?', 30_000);
		await textShown('rm -rf ./haruspex-e2e-nothing-here');
		// Never run it: the command is a fake model's.
		await (await role('button', 'Deny', 'prefix')).click();
		await browser.waitUntil(async () => (await $$('#command-approval-title').length) === 0, {
			timeoutMsg: 'the approval never went away'
		});
		// The main window was never asked.
		await browser.switchToWindow(main);
		expect(await $$('#command-approval-title').length).toBe(0);
	});

	it('agrees with the main window on the settings', async () => {
		const main = await browser.getWindowHandle();
		const detached = (await browser.getWindowHandles()).find((h) => h !== main);
		const saved = () =>
			browser.execute(() => JSON.parse(localStorage.getItem('haruspex-settings') ?? '{}'));
		// A section is saved whole, so a window with old settings would put them back.
		await browser.waitUntil(
			async () => {
				await browser.switchToWindow(detached);
				await hook('updateSettings', { shellSidebarWidth: 611 });
				await browser.switchToWindow(main);
				await hook('updateSettings', { shellMaxIterations: 33 });
				return (await saved()).shellSidebarWidth === 611;
			},
			{ timeoutMsg: "the main window put back the pop-out's old sidebar width" }
		);
	});
});
