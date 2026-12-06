/**
 * Research by email's record, as Home's card reads it: a typed wrapper over
 * `db_email_requests_list`. Core's job writes the rows.
 */
import { callRpc } from '#lib/ipc/transport.ts';
import type { EmailRequestRow } from '#lib/ipc/gen/EmailRequestRow.ts';

export type { EmailRequestRow };

export type EmailRequestState =
	'waiting_sent' | 'researching' | 'sending' | 'answered' | 'failed' | 'ignored';

export type EmailRequestReason =
	'no_sent_copy' | 'daily_limit' | 'research_failed' | 'send_failed' | 'claimed_elsewhere';

/** The job's latest rows, newest first. */
export function listEmailRequests(jobId: number, limit: number): Promise<EmailRequestRow[]> {
	return callRpc<EmailRequestRow[]>('db_email_requests_list', { jobId, limit });
}
