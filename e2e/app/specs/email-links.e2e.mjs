import { existsSync, readFileSync, rmSync } from 'node:fs';
import { REMOTE, seed, spyIpc, role } from '../helpers.mjs';
import { OPENED_LINKS } from '../paths.mjs';

/**
 * A link in the email reader opens in the user's browser, and the message
 * stays where it is. Only the real webview can tell: WebKitGTK runs no click
 * listener in a frame without scripts, which Chromium (the UI tests) does.
 */

const ACCOUNT = {
	id: 'mail',
	label: 'Mail',
	enabled: true,
	sendEnabled: false,
	provider: 'custom',
	emailAddress: 'me@example.com',
	password: '',
	imapHost: '127.0.0.1',
	imapPort: 1,
	imapTls: 'implicit',
	smtpHost: '',
	smtpPort: 465,
	smtpTls: 'implicit'
};

const MESSAGE = {
	accountId: 'mail',
	accountLabel: 'Mail',
	messageId: '7:1',
	folder: 'inbox',
	subject: 'Newsletter',
	fromName: 'News Desk',
	fromEmail: 'news@example.com',
	to: ['me@example.com'],
	cc: [],
	date: '2026-12-19T12:00:00.000Z',
	snippet: 'Read the article.',
	hasAttachments: false,
	seen: true,
	body: 'Read the article.',
	html: '<p>Read <a href="https://example.com/a?x=1&amp;y=2">the article</a>.</p>'
};

/** An Important emails card, whose menu has Inbox. Its job never runs here. */
async function addCard() {
	await browser.execute(async () => {
		const { invoke } = window.__TAURI_INTERNALS__;
		const jobId = await invoke('db_create_job', {
			input: {
				name: 'Important emails',
				description: null,
				working_dir: '',
				auto_approve_tools: false,
				job_type: 'email_digest',
				schedule_kind: 'manual',
				schedule_config: null,
				type_config: JSON.stringify({ accountIds: ['mail'], rule: 'anything' })
			}
		});
		await invoke('db_home_cards_create', {
			id: 'mail-card',
			cardType: 'important_emails',
			jobId,
			size: 'normal',
			config: '{}'
		});
	});
}

/** What the reader's frame holds, and the middle of its link in the window. */
function frameLink() {
	return browser.execute(() => {
		const frame = document.querySelector('iframe[title="Message"]');
		const link = frame?.contentDocument?.querySelector('a');
		if (!link) return null;
		const f = frame.getBoundingClientRect();
		const a = link.getBoundingClientRect();
		return {
			text: frame.contentDocument.body.textContent.trim(),
			x: Math.round(f.left + a.left + a.width / 2),
			y: Math.round(f.top + a.top + a.height / 2)
		};
	});
}

/** The addresses handed to the browser since the last call. */
function opened() {
	if (!existsSync(OPENED_LINKS)) return [];
	const urls = readFileSync(OPENED_LINKS, 'utf8').trim().split('\n');
	rmSync(OPENED_LINKS);
	return urls;
}

describe('a link in the email reader', function () {
	before(async function () {
		// Elsewhere a click would open the browser of whoever runs the tests.
		if (process.platform !== 'linux') this.skip();
		const settings = { ...REMOTE, integrations: { email: { accounts: [ACCOUNT] } } };
		await seed(settings);
		await addCard();
		await seed(settings);
		await spyIpc({ email_list_recent: [MESSAGE], email_open: MESSAGE, email_cancel: null });

		await (await role('tab', 'Home')).click();
		const card = await $('section[aria-label="Important emails"]');
		await card.waitForDisplayed();
		await card.$('button[aria-label="Card options"]').click();
		await (await role('menuitem', 'Inbox')).click();
		await (await role('button', 'Open Newsletter')).click();
		await browser.waitUntil(async () => (await frameLink()) !== null, {
			timeoutMsg: 'the message never showed'
		});
	});

	for (const button of ['left', 'middle']) {
		it(`opens in the browser on a ${button} click`, async () => {
			opened();
			const { x, y } = await frameLink();
			await browser
				.action('pointer')
				.move({ x, y })
				.down({ button: button === 'left' ? 0 : 1 })
				.up({ button: button === 'left' ? 0 : 1 })
				.perform();
			let urls = [];
			await browser.waitUntil(async () => (urls = opened()).length > 0, {
				timeoutMsg: 'nothing was opened in the browser'
			});
			expect(urls).toEqual(['https://example.com/a?x=1&y=2']);
			expect((await frameLink())?.text).toBe('Read the article.');
			expect((await browser.getWindowHandles()).length).toBe(1);
		});
	}
});
