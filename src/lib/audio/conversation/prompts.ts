/**
 * What a session's turn asks its user now, for a spoken conversation: the
 * prompts of this window's dialogs, an email to send, and the pause at a step
 * limit.
 */
import { getWindowLabel } from '#lib/agent/inferenceQueue.svelte.ts';
import type { Ask } from '#lib/audio/conversation/ask.ts';
import { askApproval, askEmail } from '#lib/audio/conversation/askApproval.ts';
import {
	askConflict,
	askLimit,
	askQuestion,
	type Question
} from '#lib/audio/conversation/askChoice.ts';
import type { ConversationTarget } from '#lib/audio/conversation/target.ts';
import { answerPrompt, currentPrompts, needsScreen } from '#lib/engine/prompts.svelte.ts';
import type { Prompt, PromptAnswer } from '#lib/engine/types.ts';
import { getEmailReviewDialog, getPendingEmailReview } from '#lib/stores/emailReview.svelte.ts';

const ids = new WeakMap<object, string>();
let lastId = 0;

function idOf(request: object): string {
	const id = ids.get(request) ?? `spoken:${++lastId}`;
	ids.set(request, id);
	return id;
}

function askPrompt(prompt: Prompt, label: string): Ask | null {
	const { promptId: id, kind, detail } = prompt;
	const answer = (a: PromptAnswer) => answerPrompt(label, id, a);
	if (kind === 'question') return askQuestion(id, detail as unknown as Question, answer);
	if (kind === 'file-conflict') return askConflict(id, String(detail.path), answer);
	return askApproval(prompt, answer);
}

/** The question that shows whether to trust a folder, by its id. Reactive. */
export function trustPrompt(): string | null {
	const trust = currentPrompts(getWindowLabel()).find((p) => p.kind === 'repo-trust');
	return trust?.promptId ?? null;
}

/** Something has to be answered on screen before the turn of `target` can go on. */
export function screenNeeded(target: ConversationTarget): boolean {
	return needsScreen(getWindowLabel(), target.sessionId());
}

/**
 * Everything that the turn of `target` waits for its user on, as far as its
 * dialog shows. A prompt of another session is left out, and so is one that
 * doesn't say whose it is. Reactive.
 */
export function openAsks(target: ConversationTarget): Ask[] {
	const session = target.sessionId();
	const label = getWindowLabel();
	const asks = currentPrompts(label)
		.filter((p) => (p.sessionId ?? p.chatId) === session)
		.map((p) => askPrompt(p, label))
		.filter((ask) => ask !== null);
	const email = getPendingEmailReview();
	if (email?.sessionId === session && getEmailReviewDialog()) {
		asks.push(askEmail(idOf(email), email));
	}
	const limit = target.checkpoint();
	if (limit) asks.push(askLimit(idOf(limit), limit, target));
	return asks;
}
