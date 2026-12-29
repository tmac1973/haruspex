import type { Prefill } from '#lib/code/fork.ts';

export type { Prefill };

/** Put `text` in a session's message box, after what the user has typed there. */
export function addToDraftOf(
	session: { readDraft: () => Prefill | null; prefill: Prefill | null },
	text: string
): void {
	const draft = session.readDraft() ?? session.prefill;
	const before = draft?.text.trimEnd();
	session.prefill = {
		text: before ? `${before}\n\n${text}` : text,
		images: draft?.images ?? []
	};
}
