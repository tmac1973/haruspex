import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { REMOTE, seed, useScenario, role, byRole, shown, spyIpc, ipcCalls } from '../helpers.mjs';

/**
 * A Code session's turn runs in haruspex-core, on a real folder: core edits
 * the file and runs the command, and the session shows them as cards.
 */
describe('a Code session', function () {
	let base = '';
	let project = '';

	before(function () {
		// The Code tab is hidden on Windows.
		if (process.platform === 'win32') this.skip();
		base = mkdtempSync(join(tmpdir(), 'haruspex-e2e-code-'));
		project = join(base, 'project');
		mkdirSync(project);
		writeFileSync(join(project, 'README.md'), '# Helo\n');
		const git = (...args) => execFileSync('git', args, { cwd: project, stdio: 'ignore' });
		git('init', '-q', '-b', 'main');
		git('-c', 'user.name=e2e', '-c', 'user.email=e2e@example.com', 'add', 'README.md');
		git('-c', 'user.name=e2e', '-c', 'user.email=e2e@example.com', 'commit', '-q', '-m', 'init');
	});

	after(() => {
		if (base) rmSync(base, { recursive: true, force: true });
	});

	/** The sidebar's row for a session whose name contains `name`. */
	const sidebarRow = (name) =>
		shown(() =>
			$$(
				`//aside[@aria-label='Code sessions']//button[contains(normalize-space(.), ${JSON.stringify(name)})]`
			)
		);
	/** The Message box of the session on show. */
	const messageBox = () => shown(() => $$('textarea[aria-label="Message"]'));
	const transcript = () => shown(() => $$('[data-testid="code-transcript"]'));

	it('edits a file and runs a command, shown as cards', async () => {
		await useScenario('code-tab');
		await seed({ ...REMOTE, codeLastRoot: project });
		await (await role('tab', 'Code')).click();

		// The new-session dialog starts from the last folder used.
		await (await role('button', 'New session')).click();
		await (await shown(() => $$(`code[title="${project}"]`))).waitForDisplayed();
		await (await role('button', 'Start session')).click();
		await role('tab', 'project · new session', 'prefix');

		const input = await messageBox();
		await input.setValue('fix the readme typo');
		await browser.keys('Enter');

		const thread = await transcript();
		await browser.waitUntil(
			async () => (await thread.getText()).includes('Fixed the typo in README.md.'),
			{ timeout: 30_000, timeoutMsg: 'the turn never answered' }
		);
		expect(readFileSync(join(project, 'README.md'), 'utf8')).toBe('# Hello\n');
		const diff = await shown(() => thread.$$('[data-testid="diff-card"]'));
		expect(await diff.getText()).toContain('README.md');
		expect(await diff.getText()).toContain('# Hello');
		// The step's arguments come from core once the step has ended, and the
		// card is drawn again when the turn's steps move onto its answer.
		const commandCard = () => shown(() => thread.$$('[data-testid="command-card"]'));
		await browser.waitUntil(
			async () =>
				(await (await commandCard()).$('code.cmd').getAttribute('title')) === 'cat README.md',
			{ timeoutMsg: 'the command card never named its command' }
		);
		const command = await commandCard();
		expect(await command.getText()).toContain('exit 0');

		// The model names the session after its first turn; the sidebar row shows
		// the folder underneath, and the tab takes the name too.
		const row = await sidebarRow('Fix README typo');
		// textContent: WebKit's driver reads a labelled button's text as empty.
		expect(await browser.execute((el) => el.textContent, row)).toMatch(/project · /);
		await role('tab', 'Fix README typo', 'prefix');

		// Open in Shell types the command into a new Shell tab, and shows it.
		await spyIpc();
		await (await shown(() => command.$$('button=Open in Shell'))).click();
		await browser.waitUntil(
			async () => (await (await role('tab', 'Shell')).getAttribute('aria-selected')) === 'true',
			{ timeoutMsg: 'the Shell tab never opened' }
		);
		// Typed at the prompt as a bracketed paste, with no Enter after it.
		await browser.waitUntil(
			async () =>
				(await ipcCalls('shell_write'))
					.map((a) => a?.data)
					.includes('\x1b[200~cat README.md\x1b[201~'),
			{ timeoutMsg: 'the command was never typed into the shell' }
		);
	});

	it('forks from a message into a new session, as a sub-tab in its own worktree', async () => {
		await (await role('tab', 'Code')).click();
		await (await role('tab', 'Fix README typo', 'prefix')).click();

		// The project is a git repository, so the fork can have its own worktree.
		await role('button', 'Branch main', 'prefix');

		// Forking the question: an empty fork with the question back in its box.
		const forks = await byRole('button', 'Fork from here');
		await forks[0].scrollIntoView();
		await forks[0].moveTo();
		await forks[0].click();
		await (await role('button', 'New worktree', 'contains')).click();
		await browser.waitUntil(
			async () =>
				(await (
					await role('tab', 'Fix README typo (fork)', 'prefix')
				).getAttribute('aria-selected')) === 'true',
			{ timeoutMsg: 'the fork never opened as the selected sub-tab' }
		);
		const forkInput = await messageBox();
		expect(await forkInput.getValue()).toBe('fix the readme typo');
		expect(await forkInput.isFocused()).toBe(true);

		// The sidebar marks it as a fork, and says of what.
		const row = await sidebarRow('Fix README typo (fork)');
		expect(await row.$('[data-testid="fork-glyph"]').isDisplayed()).toBe(true);
		expect(await row.getAttribute('title')).toMatch(/Forked from "Fix README typo"/);

		// It works in a worktree beside the project, on a branch of its own.
		await role('button', 'Branch fix-readme-typo-fork', 'prefix');
		expect(await row.getAttribute('title')).toMatch(/project-worktrees\/fix-readme-typo-fork/);
	});

	it('forks an answer read-only, and says so in its header', async () => {
		// The first session: its tab's title is its name, then its folder.
		await (await role('tab', 'Fix README typo —', 'prefix')).click();
		expect(await (await $$('[data-testid="read-only-badge"]')).length).toBe(0);

		const forks = await byRole('button', 'Fork from here');
		const last = forks[forks.length - 1];
		await last.scrollIntoView();
		await last.moveTo();
		await last.click();
		await (await role('button', 'Same folder, read-only', 'contains')).click();
		await shown(() => $$('[data-testid="read-only-badge"]'));
	});
});
