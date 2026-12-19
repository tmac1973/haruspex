/**
 * Home's Inbox: the whole INBOX of the accounts an Important emails card
 * reads, opened from the card's menu. One dialog for every card, mounted by
 * Home; this says whether it is open and for which accounts.
 */
import { parseEmailDigestConfig } from '#lib/agent/jobs/types/email-digest/config.ts';
import { getJob } from '#lib/stores/jobs.svelte.ts';

let accountIds = $state<string[] | null>(null);

/** The accounts the open Inbox may show, or null when it is closed. */
export function inboxAccountIds(): string[] | null {
	return accountIds;
}

export function openInbox(ids: string[]): void {
	accountIds = [...ids];
}

export function closeInbox(): void {
	accountIds = null;
}

/** Open the Inbox for an Important emails card's job. */
export async function openInboxForJob(jobId: number): Promise<void> {
	const job = await getJob(jobId);
	openInbox(job ? parseEmailDigestConfig(job.type_config).accountIds : []);
}
