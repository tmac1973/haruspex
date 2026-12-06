/**
 * Draft reply, from Home's Important emails card: the model writes a reply to
 * one message, streamed into an editable box, and the user sends it only
 * through the Review email dialog. Nothing here sends.
 */
import type { CoreEphemeralTurnRequest } from '#lib/ipc/gen/CoreEphemeralTurnRequest.ts';
import type { ReplyContext } from '#lib/ipc/gen/ReplyContext.ts';
import type { EmailAccount } from '#lib/stores/settings.ts';
import type { EmailDraft } from '#lib/stores/emailReview.svelte.ts';
import { emailCall } from '#lib/agent/tools/email.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { draftStarted, draftFinished } from '#lib/home/draftsInFlight.svelte.ts';

const SYSTEM_PROMPT =
	'You write email replies for the user, in their voice. Write only the reply body: no subject line, no greeting placeholder like [Name], no signature block, and nothing before or after the reply.';

export function draftPrompt(reply: ReplyContext, instruction: string): string {
	const how = instruction.trim()
		? `How to reply: ${instruction.trim()}`
		: 'Reply briefly and helpfully to what it asks or says.';
	return `Write a reply to this email.\n\n${how}\n\n${reply.quoted}`;
}

export interface DraftReplyOptions {
	account: EmailAccount;
	messageId: string;
	/** What the user wants the reply to say ("decline politely"); may be empty. */
	instruction: string;
	/** The reply so far, as it streams. */
	onDelta: (text: string) => void;
	signal: AbortSignal;
}

/**
 * The reply's recipients, subject and threading from the original, and a
 * body the model writes. A Stop aborts the turn.
 */
export async function draftReply(opts: DraftReplyOptions): Promise<EmailDraft> {
	draftStarted();
	try {
		return await writeDraft(opts);
	} finally {
		draftFinished();
	}
}

async function writeDraft(opts: DraftReplyOptions): Promise<EmailDraft> {
	const reply = await emailCall<ReplyContext>(
		'email_reply_context',
		{ account: opts.account, messageId: opts.messageId },
		opts.signal
	);
	const finalText = await runCancellable(
		{
			systemPrompt: SYSTEM_PROMPT,
			userMessage: draftPrompt(reply, opts.instruction),
			thinkingEnabled: false
		},
		opts.signal
	);
	opts.onDelta(finalText);
	return {
		accountId: opts.account.id,
		to: reply.to,
		cc: [],
		subject: reply.subject,
		body: finalText.trim(),
		quoted: reply.quoted,
		inReplyTo: reply.inReplyTo || undefined,
		references: reply.references
	};
}

/**
 * Run the one-shot turn under an id, so Stop can end it in core. Rejects at
 * once on Stop, without waiting for core to wind the turn down.
 */
async function runCancellable(
	req: Omit<CoreEphemeralTurnRequest, 'requestId'>,
	signal: AbortSignal
): Promise<string> {
	signal.throwIfAborted();
	const requestId = `draft-reply-${crypto.randomUUID()}`;
	let onAbort = () => {};
	const stopped = new Promise<never>((_, reject) => {
		onAbort = () => {
			void rpc.core_ephemeral_cancel({ requestId }).catch(() => false);
			reject(signal.reason);
		};
	});
	signal.addEventListener('abort', onAbort, { once: true });
	const turn = rpc.core_ephemeral_turn({ req: { ...req, requestId } });
	// After a Stop, core's "Cancelled" has no one waiting for it.
	void turn.catch(() => {});
	try {
		const res = await Promise.race([turn, stopped]);
		return res.finalText;
	} finally {
		signal.removeEventListener('abort', onAbort);
	}
}
