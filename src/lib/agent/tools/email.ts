import { rpc } from '#lib/ipc/rpc.ts';
import { callRpc } from '#lib/ipc/transport.ts';
import type { IpcCommand } from '#lib/ipc/commands.ts';
import { isAbortError } from '#lib/utils/error.ts';
import { type ChatMessage } from '#lib/api.ts';
import { getSettings } from '#lib/stores/settings.ts';
import { runSubAgent, toolInvokeError } from '#lib/agent/tools/_helpers.ts';
import type { EmailAccount } from '#lib/stores/settings.ts';
import { registerTool } from '#lib/agent/tools/registry.ts';
import { toolResult, toolError } from '#lib/agent/tools/types.ts';
import { selectAccounts } from '#lib/agent/tools/_accountSelector.ts';

const EMAIL_SUMMARY_MAX_TOKENS = 400;

/** Listings when the model names no number; the Rust default is the same. */
const DEFAULT_MAX_RESULTS = 25;

/** The folders `email_list_recent` reads; Rust's `MailFolder` names them the same. */
export const EMAIL_FOLDERS = ['inbox', 'sent', 'drafts', 'trash', 'junk', 'archive'] as const;
export type EmailFolder = (typeof EMAIL_FOLDERS)[number];

// Hand-written: the Rust structs are serde, not ts-exported.
export interface EmailListing {
	accountId: string;
	accountLabel: string;
	/** `"<uidvalidity>:<uid>"` in the inbox, `"sent:<uidvalidity>:<uid>"` elsewhere. */
	messageId: string;
	folder: EmailFolder;
	subject: string;
	fromName: string;
	fromEmail: string;
	/** Recipients' addresses, outside the inbox only. */
	to?: string[];
	date: string;
	snippet: string;
	hasAttachments: boolean;
	/** Read already (IMAP \Seen). */
	seen: boolean;
}

export interface NormalizedEmailMessage {
	accountId: string;
	accountLabel: string;
	messageId: string;
	subject: string;
	fromName: string;
	fromEmail: string;
	to: string[];
	cc: string[];
	replyTo: string;
	date: string;
	body: string;
	hasAttachments: boolean;
	rfcMessageId: string;
	inReplyTo: string;
	references: string[];
}

/** `email_open`: the full message with its HTML part, for Home's reader only. */
export interface ReaderEmailMessage extends NormalizedEmailMessage {
	/** Absent for a text-only message or one too large to download whole. */
	html?: string;
}

interface EmailSummarizerInput {
	subject: string;
	fromName: string;
	fromEmail: string;
	date: string;
	body: string;
}

/**
 * Resolve an account selector to concrete stored EmailAccount(s).
 * Matches by UUID first, then case-insensitive label, then the visible
 * email address (what the user — and therefore the model — most
 * naturally identifies an account by). Empty/undefined returns all
 * enabled accounts (multi-account fan-out).
 */
export function resolveEmailAccounts(selector?: string): EmailAccount[] {
	const all = getSettings().integrations.email.accounts.filter((a) => a.enabled);
	return selectAccounts(all, selector, (a) => a.emailAddress);
}

/**
 * Invoke an email command under a fresh call id, and cancel it on the Rust
 * side when the turn is aborted: a stalled server otherwise holds the call
 * (and the IMAP session) until its own time limit.
 */
export async function emailCall<T>(
	command: IpcCommand,
	args: Record<string, unknown>,
	signal?: AbortSignal
): Promise<T> {
	const callId = crypto.randomUUID();
	const cancel = () => void rpc.email_cancel({ callId }).catch(() => {});
	signal?.addEventListener('abort', cancel, { once: true });
	try {
		return await callRpc<T>(command, { ...args, callId });
	} finally {
		signal?.removeEventListener('abort', cancel);
	}
}

// --- Registration ---

registerTool({
	category: 'email',
	schema: {
		type: 'function',
		function: {
			name: 'email_list_recent',
			description:
				'List recent email messages in one folder (the inbox unless folder says otherwise). Returns metadata only (subject, sender, recipients outside the inbox, date, snippet) — no bodies. Omit account_id to query all enabled accounts.',
			parameters: {
				type: 'object',
				properties: {
					account_id: {
						type: 'string',
						description:
							'Optional — target a specific account by accountId UUID, label, or email address. Omit to query all enabled accounts.'
					},
					folder: {
						type: 'string',
						enum: [...EMAIL_FOLDERS],
						description:
							'Which folder to list. Default inbox. Use sent for mail the user sent (e.g. the Sent copy of a reply), drafts for unsent drafts. Other folders are not reachable.'
					},
					hours: {
						type: 'integer',
						minimum: 1,
						description:
							'Only return messages from the last N hours. Use this for "recent" / "today" / "in the last few hours" requests.'
					},
					since_date: {
						type: 'string',
						description:
							'Alternative date floor in IMAP SINCE format (e.g. "10-Apr-2026"). Mutually exclusive with hours; if both are set, hours wins.'
					},
					from: {
						type: 'string',
						description:
							'Substring filter on the sender. Matched case-insensitively against the From header. Example: "alice" or "example.com".'
					},
					subject_contains: {
						type: 'string',
						description: 'Substring filter on the Subject header. Case-insensitive.'
					},
					to: {
						type: 'string',
						description:
							'Substring filter on the recipients (To header). Case-insensitive. Most useful with folder sent.'
					},
					max_results: {
						type: 'integer',
						minimum: 1,
						maximum: 50,
						description: 'Upper bound on results. Default 25. Raise to 50 for multi-day windows.'
					}
				}
			}
		}
	},
	displayLabel: () => 'email',
	async execute(args, ctx) {
		const accountId = args.account_id as string | undefined;
		const folder = (args.folder as string | undefined) || 'inbox';
		if (!(EMAIL_FOLDERS as readonly string[]).includes(folder)) {
			return toolResult(
				toolError(`Unknown folder ${folder}. Use one of: ${EMAIL_FOLDERS.join(', ')}.`)
			);
		}
		const accounts = resolveEmailAccounts(accountId);
		if (accounts.length === 0) {
			return toolResult(
				toolError(
					accountId
						? `No enabled email account with id ${accountId}.`
						: 'No email accounts are enabled. Ask the user to add one in Settings → Integrations.'
				)
			);
		}

		// Every account at once: one slow server should not hold up the rest.
		const settled = await Promise.allSettled(
			accounts.map((account) =>
				emailCall<EmailListing[]>(
					'email_list_recent',
					{
						account,
						hours: (args.hours as number | undefined) ?? null,
						sinceDate: (args.since_date as string | undefined) ?? null,
						from: (args.from as string | undefined) ?? null,
						subjectContains: (args.subject_contains as string | undefined) ?? null,
						maxResults: (args.max_results as number | undefined) ?? null,
						to: (args.to as string | undefined) ?? null,
						folder
					},
					ctx.signal
				)
			)
		);
		if (ctx.signal?.aborted) throw new DOMException('Aborted', 'AbortError');

		const messages: EmailListing[] = [];
		const errors: { account: string; error: string }[] = [];
		settled.forEach((r, i) => {
			if (r.status === 'fulfilled') messages.push(...r.value);
			else errors.push({ account: accounts[i].label, error: String(r.reason) });
		});
		messages.sort((a, b) => b.date.localeCompare(a.date));
		const maxResults = (args.max_results as number | undefined) ?? DEFAULT_MAX_RESULTS;
		// Errors are kept apart, so trimming the list can never drop one.
		const result = errors.length
			? { messages: messages.slice(0, maxResults), errors }
			: { messages: messages.slice(0, maxResults) };
		return toolResult(JSON.stringify(result));
	}
});

registerTool({
	category: 'email',
	usesModel: true,
	schema: {
		type: 'function',
		function: {
			name: 'email_summarize_message',
			description:
				'Summarize a single email message via a focused sub-agent. Returns a 2-4 sentence summary covering sender, topic, and action items.',
			parameters: {
				type: 'object',
				properties: {
					account_id: {
						type: 'string',
						description: 'Account selector — pass the accountId from the listing.'
					},
					message_id: {
						type: 'string',
						description: 'The id of the specific message to summarize (from the listing).'
					},
					focus: {
						type: 'string',
						description:
							'Optional — a specific question to bias the summary toward ("what action does the sender want?", "is there a deadline mentioned?"). Leave blank for a general summary.'
					}
				},
				required: ['account_id', 'message_id']
			}
		}
	},
	displayLabel: () => 'email',
	async execute(args, ctx) {
		const accountId = args.account_id as string;
		const messageId = args.message_id as string;
		const focus = (args.focus as string | undefined) ?? '';

		const [account] = resolveEmailAccounts(accountId);
		if (!account) {
			return toolResult(toolError(`No enabled email account with id ${accountId}.`));
		}

		let input: EmailSummarizerInput;
		try {
			input = await emailCall<EmailSummarizerInput>(
				'email_prepare_summary',
				{ account, messageId },
				ctx.signal
			);
		} catch (e) {
			if (ctx.signal?.aborted) throw e;
			return toolResult(toolInvokeError('email_prepare_summary', e));
		}

		if (!input.body.trim()) {
			return toolResult(
				`Message has no body content. From ${input.fromName || input.fromEmail}, subject ${input.subject}.`
			);
		}

		const systemPrompt =
			'You are an email summarizer. Given ONE email message, produce a short, factual summary for a busy reader.\n\n' +
			'Rules:\n' +
			'- 2-4 sentences, plain prose, no markdown.\n' +
			'- Cover who sent it, what it is about, and any action the sender is asking for.\n' +
			'- Name any concrete dates, amounts, or deadlines mentioned in the body.\n' +
			'- Do NOT refuse to summarize marketing or promotional content — note the category and the key offer.\n' +
			'- Do NOT add preamble, meta-commentary, or closing remarks. Output only the summary text.';

		const focusLine = focus ? `Focus: ${focus}\n\n` : '';
		const userPrompt =
			`${focusLine}From: ${input.fromName} <${input.fromEmail}>\n` +
			`Date: ${input.date}\n` +
			`Subject: ${input.subject}\n\n` +
			`Body:\n${input.body}`;

		const messages: ChatMessage[] = [
			{ role: 'system', content: systemPrompt },
			{ role: 'user', content: userPrompt }
		];

		try {
			const summary = await runSubAgent(
				messages,
				EMAIL_SUMMARY_MAX_TOKENS,
				ctx.signal,
				ctx.backend
			);
			const finalSummary =
				summary || `[summarizer returned nothing — body preview: ${input.body.slice(0, 200)}]`;
			return toolResult(
				JSON.stringify({
					accountId: account.id,
					messageId,
					subject: input.subject,
					from: `${input.fromName} <${input.fromEmail}>`,
					date: input.date,
					summary: finalSummary
				})
			);
		} catch (e) {
			if (isAbortError(e)) throw e;
			return toolResult(toolInvokeError('email_summarize_message sub-agent', e));
		}
	}
});

registerTool({
	category: 'email',
	schema: {
		type: 'function',
		function: {
			name: 'email_read_full',
			description:
				'Fetch the full body of a single message verbatim. Use only when the user needs exact text or the summary was insufficient.',
			parameters: {
				type: 'object',
				properties: {
					account_id: {
						type: 'string',
						description: 'Account selector — pass the accountId from the listing.'
					},
					message_id: {
						type: 'string',
						description: 'The id of the specific message to read (from the listing).'
					}
				},
				required: ['account_id', 'message_id']
			}
		}
	},
	displayLabel: () => 'email',
	async execute(args, ctx) {
		const accountId = args.account_id as string;
		const messageId = args.message_id as string;
		const [account] = resolveEmailAccounts(accountId);
		if (!account) {
			return toolResult(toolError(`No enabled email account with id ${accountId}.`));
		}
		try {
			const msg = await emailCall<NormalizedEmailMessage>(
				'email_read_full',
				{ account, messageId },
				ctx.signal
			);
			return toolResult(JSON.stringify(msg));
		} catch (e) {
			if (ctx.signal?.aborted) throw e;
			return toolResult(toolInvokeError('email_read_full', e));
		}
	}
});
