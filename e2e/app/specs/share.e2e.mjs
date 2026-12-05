import {
	REMOTE,
	seed,
	sendChat,
	useScenario,
	role,
	shown,
	textShown,
	spyIpc,
	ipcCalls
} from '../helpers.mjs';

/** An account that may send, so Email is offered; and a Google contacts account. */
const ACCOUNTS = {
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
	},
	dav: {
		accounts: [
			{
				id: 'd1',
				kind: 'google',
				label: 'Google',
				enabled: true,
				address: '',
				username: '',
				password: '',
				passwordRef: 'dav:d1',
				calendarUrl: null,
				contactsUrl: null,
				hasCalendars: false,
				hasContacts: true
			}
		]
	}
};

/**
 * What leaves the app is answered here instead: the print window, the send,
 * the files staged for it, and the contacts a Google account would list.
 */
const STUBS = {
	print_open: null,
	email_send: { messageId: 'e2e@example.com' },
	email_part_stage: 'part-1',
	email_part_drop: null,
	dav_contact_addresses: {
		addresses: [
			{ name: 'Sam Lee', email: 'sam@example.com', accountLabel: 'Google' },
			{ name: 'Samantha Ortiz', email: 'sortiz@example.com', accountLabel: 'Google' }
		],
		problems: []
	}
};

/** Start the app with the accounts, and get the scripted answer to share. */
async function answer(settings = {}) {
	await useScenario('chat-hello');
	await seed({ ...REMOTE, integrations: ACCOUNTS, ...settings });
	await spyIpc(STUBS);
	// A chat of its own: the app keeps its data across a spec's tests, and an
	// earlier test's answer would be found (and clicked) before this one lands.
	await (await role('button', '+ New Chat')).click();
	await sendChat('hello there');
	await textShown('Hello from the fake model.', 30_000);
	// The answer's actions show once the turn has ended.
	await role('button', 'Email this answer', 'exact', 30_000);
}

const dialog = () => shown(() => $$('[role="dialog"]'));
// The dialog's own: Chat's composer has a Send button too.
const dialogButton = (name) =>
	shown(() => $$(`//*[@role='dialog']//button[normalize-space(.)='${name}']`));
// The dialog's first address field is To; Cc follows it.
const toField = async () => (await (await dialog()).$$('input[role="combobox"]'))[0];
const messageField = async () => (await dialog()).$('textarea[aria-label="Message"]');

/** Put `text` in a field as typing would leave it, newlines and all, in one go. */
async function fill(el, text) {
	await browser.execute(
		(el, text) => {
			el.focus();
			Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), 'value').set.call(el, text);
			el.dispatchEvent(new Event('input', { bubbles: true }));
		},
		el,
		text
	);
}

/** Sharing a chat answer: its turn runs in haruspex-core, the rest in the window. */
describe('sharing an answer', () => {
	it('an answer and its conversation go to a print window', async () => {
		await answer();

		await (await role('button', 'Print this answer')).click();
		await browser.waitUntil(async () => (await ipcCalls('print_open')).length === 1, {
			timeoutMsg: 'the answer never went to print'
		});
		const [one] = await ipcCalls('print_open');
		expect(one.doc.html).toContain('Hello from the fake model.');
		expect(one.doc.html).not.toContain('hello there');

		await (await role('button', 'Print conversation')).click();
		await browser.waitUntil(async () => (await ipcCalls('print_open')).length === 2, {
			timeoutMsg: 'the conversation never went to print'
		});
		const [, all] = await ipcCalls('print_open');
		expect(all.doc.html).toContain('hello there');
		expect(all.doc.html).toContain('Hello from the fake model.');
	});

	it('Email opens a new message to address, with no Note', async () => {
		await answer();

		await (await role('button', 'Email this answer')).click();
		await textShown('Review email');
		expect(await (await toField()).isFocused()).toBe(true);
		expect(await (await messageField()).getValue()).toMatch(/Hello from the fake model\./);
		expect(await $$(`//*[@role='dialog']//label[span='Note']`).length).toBe(0);
		await (await role('button', 'Discard')).click();

		await (await role('button', 'Email conversation')).click();
		await browser.waitUntil(
			async () => /^\*\*You:\*\*\n\nhello there/.test(await (await messageField()).getValue()),
			{ timeoutMsg: 'the conversation never filled the message' }
		);
		await (await role('button', 'Discard')).click();
		expect(await ipcCalls('email_send')).toHaveLength(0);
	});

	it('an answer goes as text and HTML, and Preview shows it', async () => {
		await answer();

		await (await role('button', 'Email this answer')).click();
		await (await toField()).setValue('sam@example.com');
		await (await role('button', 'Preview')).click();
		const preview = await shown(() => $$('[role="dialog"] [aria-label="Preview"]'));
		expect(await preview.getText()).toContain('Hello from the fake model.');
		await (await dialogButton('Send')).click();

		await browser.waitUntil(async () => (await ipcCalls('email_send')).length === 1, {
			timeoutMsg: 'the email was never sent'
		});
		const [send] = await ipcCalls('email_send');
		expect(send.message.to).toEqual(['sam@example.com']);
		expect(send.message.body).toContain('Hello from the fake model.');
		expect(send.message.html).toContain('<p>Hello from the fake model.');
		expect(send.message.parts).toEqual([]);
	});

	/**
	 * The preview is a white page whatever the theme: in the dark theme, the
	 * dialog's own text colour (light) once won on headings and paragraphs.
	 */
	it('the email preview is dark text on white in the dark theme', async () => {
		await answer({ theme: 'dark' });
		await (await role('button', 'Email this answer')).click();
		await fill(
			await messageField(),
			'# Title\n\n## Section\n\nA paragraph with a [link](https://example.com).\n\n- item'
		);
		await (await role('button', 'Preview')).click();
		const preview = await shown(() => $$('[role="dialog"] [aria-label="Preview"]'));
		const colours = await browser.execute(
			(el) =>
				Object.fromEntries(
					['h1', 'h2', 'p', 'li', 'a'].map((t) => {
						const found = el.querySelector(t);
						return [t, found ? getComputedStyle(found).color : null];
					})
				),
			preview
		);
		const dark = 'rgb(34, 34, 34)';
		expect(colours).toEqual({ h1: dark, h2: dark, p: dark, li: dark, a: 'rgb(26, 95, 180)' });
		await (await role('button', 'Discard')).click();
	});

	it('To suggests contacts and adds one with their name', async () => {
		await answer();

		await (await role('button', 'Email this answer')).click();
		const to = await toField();
		await to.setValue('sam');
		const options = () => $$('[role="dialog"] [role="option"]');
		await browser.waitUntil(async () => (await options().length) === 2, {
			timeoutMsg: 'the contacts were never suggested'
		});
		await browser.keys('ArrowDown');
		await browser.keys('Enter');
		await browser.waitUntil(
			async () => (await to.getValue()) === 'Samantha Ortiz <sortiz@example.com>, ',
			{ timeoutMsg: 'the picked contact never went into To' }
		);

		// Esc closes the list, not the dialog.
		await browser.keys(['s', 'a']);
		await browser.waitUntil(async () => (await options().length) === 2, {
			timeoutMsg: 'the contacts were never suggested again'
		});
		await browser.keys('Escape');
		await browser.waitUntil(async () => (await options().length) === 0, {
			timeoutMsg: 'Esc never closed the list'
		});
		await textShown('Review email');

		await to.setValue('Samantha Ortiz <sortiz@example.com>');
		await (await dialogButton('Send')).click();
		await browser.waitUntil(async () => (await ipcCalls('email_send')).length === 1, {
			timeoutMsg: 'the email was never sent'
		});
		const [send] = await ipcCalls('email_send');
		expect(send.message.to).toEqual(['Samantha Ortiz <sortiz@example.com>']);
	});
});
