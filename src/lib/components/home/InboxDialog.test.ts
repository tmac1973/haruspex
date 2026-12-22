import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import type { EmailListing } from '#lib/agent/tools/email.ts';
import type { EmailAccount } from '#lib/stores/settings.ts';

const account = {
	id: 'w',
	label: 'Work',
	emailAddress: 'me@example.com',
	enabled: true,
	sendEnabled: false
} as EmailAccount;

function listing(uid: number, seen: boolean): EmailListing {
	return {
		accountId: 'w',
		accountLabel: 'Work',
		messageId: `7:${uid}`,
		folder: 'inbox',
		subject: `Message ${uid}`,
		fromName: 'Ann',
		fromEmail: 'ann@example.com',
		to: [],
		date: new Date().toISOString(),
		snippet: '',
		seen,
		hasAttachments: false
	} as EmailListing;
}

const m = vi.hoisted(() => ({
	markRead: vi.fn(async () => {}),
	emailCall: vi.fn()
}));
vi.mock('#lib/agent/tools/email.ts', () => ({ emailCall: m.emailCall }));
vi.mock('#lib/ipc/rpc.ts', () => ({ rpc: { email_mark_read: m.markRead } }));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({ integrations: { email: { accounts: [account] } }, proxy: {} })
	})
);

import InboxDialog from './InboxDialog.svelte';
import { closeInbox, openInbox } from '#lib/home/emailInbox.svelte.ts';

beforeEach(() => {
	closeInbox();
	m.markRead.mockClear();
	m.markRead.mockImplementation(async () => {});
	m.emailCall.mockImplementation(async (command: string, args: { messageId?: string }) => {
		if (command === 'email_list_recent') return [listing(2, false), listing(1, true)];
		if (command === 'email_open') {
			const uid = Number(args.messageId?.split(':')[1]);
			return { ...listing(uid, false), cc: [], body: 'Hello' };
		}
		throw new Error(`unexpected ${command}`);
	});
});

async function openFirst(name: string) {
	openInbox(['w']);
	render(InboxDialog);
	await fireEvent.click(await screen.findByRole('button', { name: `Open ${name}` }));
	await screen.findByText('Hello');
	await fireEvent.click(screen.getByText('Close', { selector: 'button' }));
	return screen.findByRole('button', { name: `Open ${name}` });
}

describe('InboxDialog', () => {
	it('marks an unread message read once it has opened', async () => {
		const row = await openFirst('Message 2');
		expect(m.markRead).toHaveBeenCalledWith({ account, messageId: '7:2' });
		expect(row.closest('li')?.classList.contains('unread')).toBe(false);
	});

	it('leaves a read message alone', async () => {
		await openFirst('Message 1');
		expect(m.markRead).not.toHaveBeenCalled();
	});

	it('shows it unread again when the server refuses', async () => {
		m.markRead.mockImplementation(async () => {
			throw new Error('no');
		});
		const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
		const row = await openFirst('Message 2');
		await waitFor(() => expect(row.closest('li')?.classList.contains('unread')).toBe(true));
		warn.mockRestore();
	});
});
