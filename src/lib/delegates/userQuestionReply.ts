/**
 * A question core asks through `InteractionDelegate::ask_user`, and the answer
 * it takes back. Core sends `{ question, options: string[], multi_select }`,
 * and may add `option_details` (an option's description and mark, by label),
 * `image` (a picture in the image cache the question is about), `body`
 * (longer markdown shown under the question), `asked_by` (the MCP server that
 * asks) and `decline` (the button that turns it down), and names the turn that
 * asks in `session_id`. It reads the reply's `answer` as ONE STRING: an answer sent in the dialog's own shape
 * reached the model, and a job's approval check, as a blob of JSON. The
 * desktop window and the browser page both answer through here.
 */

import type {
	UserAnswer,
	UserQuestionOption,
	UserQuestionRequest
} from '#lib/stores/userQuestion.svelte.ts';
import { registerLocalImage } from '#lib/images/resolve.svelte.ts';
import { getOpenViews } from '#lib/stores/code/registry.svelte.ts';

/** What core says about one option, by its label. */
function optionOf(label: string, details: unknown): UserQuestionOption {
	const found = Array.isArray(details)
		? details.find(
				(d): d is Record<string, unknown> =>
					typeof d === 'object' && d !== null && (d as Record<string, unknown>).label === label
			)
		: undefined;
	return {
		label,
		...(typeof found?.description === 'string' ? { description: found.description } : {}),
		...(found?.recommended === true ? { recommended: true } : {})
	};
}

/** The URL the dialog shows core's picture by, once it is registered. */
function imageUrlOf(image: unknown): string | null {
	if (typeof image !== 'object' || image === null) return null;
	const { hash, mime, width, height } = image as Record<string, unknown>;
	if (typeof hash !== 'string' || typeof width !== 'number' || typeof height !== 'number') {
		return null;
	}
	return registerLocalImage(hash, {
		mime: typeof mime === 'string' ? mime : 'image/png',
		width,
		height,
		source: 'generated'
	});
}

/**
 * Who asks, from core's `session_id`: a job run's is `job-<job>-run-<run>`
 * (the pipelines' `format!`), and a Code session's is its own id. A chat, a
 * shell and a notebook send their ids too, which look like a Code session's:
 * one this window doesn't have open as a Code session is named as a chat.
 */
function ownerOf(sessionId: unknown): Pick<UserQuestionRequest, 'sessionId' | 'chatId' | 'runId'> {
	if (typeof sessionId !== 'string' || !sessionId) return {};
	const run = /^job-\d+-run-(\d+)$/.exec(sessionId);
	if (run) return { runId: Number(run[1]) };
	return getOpenViews().some((v) => v.id === sessionId) ? { sessionId } : { chatId: sessionId };
}

/** The dialog request for a question core sent. */
export function coreQuestionRequest(payload: Record<string, unknown>): UserQuestionRequest {
	const options = Array.isArray(payload.options)
		? payload.options.filter((v): v is string => typeof v === 'string')
		: [];
	const imageUrl = imageUrlOf(payload.image);
	const text = (v: unknown) => (typeof v === 'string' && v.trim() ? v : null);
	const body = text(payload.body);
	const askedBy = text(payload.asked_by);
	const decline = text(payload.decline);
	return {
		question: typeof payload.question === 'string' ? payload.question : '',
		options: options.map((label) => optionOf(label, payload.option_details)),
		...(payload.multi_select === true ? { allowMultiple: true } : {}),
		...(imageUrl ? { imageUrl } : {}),
		...(body ? { body } : {}),
		...(askedBy ? { askedBy } : {}),
		...(decline ? { decline } : {}),
		...ownerOf(payload.session_id)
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
