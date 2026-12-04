/**
 * A question core asks through `InteractionDelegate::ask_user`, and the answer
 * it takes back. Core sends `{ question, options: string[], multi_select }`
 * and reads the reply's `answer` as ONE STRING: an answer sent in the dialog's
 * own shape reached the model, and a job's approval check, as a blob of JSON.
 * The desktop window and the browser page both answer through here.
 */

import type { UserAnswer, UserQuestionRequest } from '#lib/stores/userQuestion.svelte.ts';

/** The dialog request for a question core sent. */
export function coreQuestionRequest(payload: Record<string, unknown>): UserQuestionRequest {
	const options = Array.isArray(payload.options)
		? payload.options.filter((v): v is string => typeof v === 'string')
		: [];
	return {
		question: typeof payload.question === 'string' ? payload.question : '',
		options: options.map((label) => ({ label })),
		...(payload.multi_select === true ? { allowMultiple: true } : {})
	};
}

/**
 * The user's answer as the text core hands on: what they typed, or the
 * option they picked exactly as core offered it, so a caller can match on it.
 * Several picks are joined with ", ", and a note added to them follows.
 */
export function coreAnswerText(answer: UserAnswer): string {
	if (answer.kind === 'freeText') return answer.text;
	const picked = answer.labels.join(', ');
	const note = answer.note?.trim();
	if (!note) return picked;
	return picked ? `${picked}\n\n${note}` : note;
}
