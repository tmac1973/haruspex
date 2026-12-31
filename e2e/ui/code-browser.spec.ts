/**
 * A Code session open in a browser on Remote control, beside the desktop's
 * window: the test is the host, and the turns the other side runs.
 */
import type { Page } from '@playwright/test';
import { test, expect, callsOf } from './fixtures';

test.use({
	runs: 'browser',
	settings: { codeLastRoot: '/e2e/project' },
	userAgent: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome'
});

const thread = (app: Page) => app.getByTestId('code-transcript');
const stop = (app: Page) => app.getByRole('button', { name: 'Stop', exact: true });
const mock = (app: Page, cmd: string, value: unknown) =>
	app.evaluate(([cmd, value]) => window.__e2e!.mock(cmd as string, value), [cmd, value] as const);

/** Open a new session, and resolve to its id. */
async function open(app: Page): Promise<string> {
	await app.getByRole('tab', { name: 'Code' }).click();
	await app.getByRole('button', { name: 'New session' }).first().click();
	await app.getByRole('button', { name: 'Start session' }).click();
	await expect(app.getByRole('textbox', { name: 'Message' })).toBeEnabled();
	const [{ sessionId }] = (await callsOf(app, 'code_pr_get')) as { sessionId: string }[];
	return sessionId;
}

/** Core tells the page about turn `turn` of the session. */
const tell = (app: Page, id: string, turn: string, event: object) =>
	app.evaluate((event) => window.__e2e!.tell(event as never), {
		session_id: id,
		turn_id: turn,
		...event
	});

const word = (delta: string) => ({ type: 'tokenDelta', delta, provisional: false });

/** Core runs `turn`, which another page sent, and has published `events` of it. */
async function runs(app: Page, id: string, turn: string, opening: string, text: string) {
	const events = [{ session_id: id, turn_id: turn, ...word(text) }];
	await mock(app, 'code_turn_live', {
		turnId: turn,
		opening,
		at: null,
		notice: false,
		events,
		seq: 0
	});
	await tell(app, id, turn, { type: 'codeSessionTurn', finished: false });
}

test('a turn that another page sent shows, and stops from here', async ({ app }) => {
	const id = await open(app);
	await runs(app, id, 't1', 'fix the typo', 'Reading the ');
	await expect(thread(app)).toContainText('fix the typo');
	await expect(thread(app)).toContainText('Reading the');
	await tell(app, id, 't1', word('README.'));
	await expect(thread(app)).toContainText('Reading the README.');

	await app.getByRole('textbox', { name: 'Message' }).fill('and the docs');
	await app.keyboard.press('Enter');
	await expect.poll(() => callsOf(app, 'code_steer_turn')).toHaveLength(1);
	expect(await callsOf(app, 'code_send_turn')).toEqual([]);

	await stop(app).click();
	await expect.poll(() => callsOf(app, 'code_cancel_turn')).toHaveLength(1);
	await tell(app, id, 't1', { type: 'turnError', message: 'Stream cancelled', cancelled: true });
	await tell(app, id, 't1', { type: 'codeSessionTurn', finished: true });
	await expect(thread(app)).toContainText('Stopped.');
	await expect(thread(app)).not.toContainText('Stream cancelled');
	await expect(stop(app)).toHaveCount(0);
});

test('a turn that another page takes the place of says so', async ({ app }) => {
	const id = await open(app);
	await mock(app, 'code_send_turn', { sessionId: id, turnId: 'mine' });
	await app.getByRole('textbox', { name: 'Message' }).fill('fix the typo');
	await app.keyboard.press('Enter');
	await expect.poll(() => callsOf(app, 'code_send_turn')).toHaveLength(1);
	await tell(app, id, 'mine', word('Reading the README.'));
	await expect(thread(app)).toContainText('Reading the README.');

	await mock(app, 'code_turn_outcome', {
		turnId: 'mine',
		added: [],
		fromUser: [],
		fileChanges: [],
		undeliveredSteering: [],
		finished: true,
		error: 'Stream cancelled',
		replaced: true
	});
	await runs(app, id, 'theirs', 'write a test', 'Writing ');
	await tell(app, id, 'mine', { type: 'turnError', message: 'Stream cancelled', cancelled: true });
	await expect(thread(app)).toContainText(
		'Stopped: another window or browser started a turn in this session.'
	);
	await expect(thread(app)).not.toContainText('Stream cancelled');
	await expect(thread(app)).toContainText('write a test');
	await expect(thread(app)).toContainText('Writing');
	await expect(stop(app)).toBeVisible();
});

test('a file name opens the file to read', async ({ app }) => {
	const id = await open(app);
	await mock(app, 'code_send_turn', { sessionId: id, turnId: 'mine' });
	await mock(app, 'code_session_read_file', {
		path: 'src/main.ts',
		content: 'export const answer = 42;',
		truncated: false
	});
	await app.getByRole('textbox', { name: 'Message' }).fill('where is it');
	await app.keyboard.press('Enter');
	await expect.poll(() => callsOf(app, 'code_send_turn')).toHaveLength(1);
	await tell(app, id, 'mine', word('It is in src/main.ts:1.'));
	await tell(app, id, 'mine', { type: 'turnComplete', stop_reason: null });
	await thread(app).locator('[data-action="code-path"]').click();
	await expect(app.getByText('export const answer = 42;')).toBeVisible();
	expect(await callsOf(app, 'code_session_read_file')).toEqual([
		{ sessionId: id, path: 'src/main.ts' }
	]);
});

test('the folder opens as a list of files to read and download', async ({ app }) => {
	const id = await open(app);
	await mock(app, 'code_session_list_files', {
		path: '',
		folders: ['src'],
		files: [{ name: 'README.md', size: 2048 }],
		truncated: false
	});
	await mock(app, 'code_session_read_file', {
		path: 'README.md',
		content: 'Read me first.',
		truncated: false
	});
	await app.getByTitle('see and download its files').click();
	const files = app.getByRole('dialog', { name: 'project' });
	await expect(files.getByRole('button', { name: 'src', exact: true })).toBeVisible();
	await expect(files).toContainText('2.0 KB');
	expect(await callsOf(app, 'folder_open')).toEqual([]);

	// Escape closes the file, then the list under it.
	await files.getByRole('button', { name: 'README.md', exact: true }).click();
	await expect(app.getByText('Read me first.')).toBeVisible();
	await app.keyboard.press('Escape');
	await expect(app.getByText('Read me first.')).toHaveCount(0);
	await expect(files).toBeVisible();

	const saved = app.waitForEvent('download');
	await files.getByRole('button', { name: /^Download this folder/ }).click();
	const download = await saved;
	expect(download.suggestedFilename()).toBe('project.zip');
	expect(new URL(download.url()).pathname).toBe(`/api/v1/code-session/${id}/download`);

	await app.keyboard.press('Escape');
	await expect(files).toHaveCount(0);
});
