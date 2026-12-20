/**
 * One email account's INBOX, in memory, for the UI end-to-end tests: enough
 * of the email commands for Home's Inbox to list, page and open messages, and
 * to show a message's web pictures and mark it read.
 */
import type { EmailListing, ReaderEmailMessage } from '#lib/agent/tools/email.ts';

type Args = Record<string, unknown> | undefined;

const VALIDITY = 7;
/** Newest first: UID 60 down to 1, so a page of 50 leaves 10 for Show more. */
/** Messages the Inbox has marked read. */
const READ = new Set<number>();

const UIDS = Array.from({ length: 60 }, (_, i) => 60 - i);

function listing(uid: number): EmailListing {
	return {
		accountId: 'e2e-mail',
		accountLabel: 'E2E',
		messageId: `${VALIDITY}:${uid}`,
		folder: 'inbox',
		subject: uid % 2 ? `Newsletter ${uid}` : `Plain note ${uid}`,
		fromName: uid % 2 ? 'News Desk' : 'Ann Example',
		fromEmail: uid % 2 ? 'news@example.com' : 'ann@example.com',
		date: new Date(Date.UTC(2026, 11, 19, 12) - (60 - uid) * 3_600_000).toISOString(),
		snippet: `The start of message ${uid}.`,
		hasAttachments: false,
		seen: uid < 55 || READ.has(uid)
	};
}

function uidOf(handle: unknown): number {
	return Number(String(handle).split(':').pop());
}

export const EMAIL_DB: Record<string, (args: Args) => unknown> = {
	email_cancel: () => null,
	email_list_recent: (a) => {
		const max = Number(a?.maxResults ?? 25);
		const before = a?.before ? uidOf(a.before) : Infinity;
		return UIDS.filter((u) => u < before)
			.slice(0, max)
			.map((u) => ({ ...listing(u), accountId: String((a?.account as { id?: string })?.id) }));
	},
	email_open: (a): ReaderEmailMessage => {
		const uid = uidOf(a?.messageId);
		const l = listing(uid);
		return {
			accountId: String((a?.account as { id?: string })?.id),
			accountLabel: l.accountLabel,
			messageId: l.messageId,
			subject: l.subject,
			fromName: l.fromName,
			fromEmail: l.fromEmail,
			to: ['me@example.com'],
			cc: [],
			replyTo: '',
			date: l.date,
			body: `Plain text of message ${uid}.`,
			hasAttachments: false,
			rfcMessageId: `m${uid}@example.com`,
			inReplyTo: '',
			references: [],
			html:
				uid % 2
					? `<html><body><h1 style="color:#c40">Issue ${uid}</h1><p>Read <a href="https://example.com/a">the article</a>.</p><img src="https://images.example.com/banner.png" alt="Banner" width="120" height="30"><img src="https://track.example.com/p.gif" alt="tracker"><img alt="inline" width="20" height="20" src="data:image/gif;base64,R0lGODlhAQABAIAAAP///wAAACwAAAAAAQABAAACAkQBADs="></body></html>`
					: undefined
		};
	},
	email_trash: () => null,
	email_mark_read: (a) => {
		READ.add(uidOf(a?.messageId));
		return null;
	},
	// A 1×1 orange PNG for every web picture, as if each one fetched.
	email_pictures: (a): Record<string, string> =>
		Object.fromEntries(
			((a?.urls as string[] | undefined) ?? []).map((url) => [
				url,
				'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP438AAAAQBAYDFKhhdAAAAAElFTkSuQmCC'
			])
		)
};
