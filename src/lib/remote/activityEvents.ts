/**
 * What guests are doing, as Rust reports it.
 *
 * A guest's turn runs in `haruspex-core`, with no window taking part
 * (`src-tauri/src/remote/turns.rs`). For each thing the turn does, Rust emits
 * `remote://activity`, and this puts it where the owner looks: the panel in
 * Settings → Guest chat (`activity.svelte.ts`), and the sidebar, where a
 * guest's thread is an ordinary conversation.
 */
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

import { noteAdmitted, noteAnswer, noteFinished, notePrompt } from '#lib/remote/activity.svelte.ts';
import { noteExternalConversation } from '#lib/stores/chat.svelte.ts';

/** `GuestActivity` in `src-tauri/src/remote/turns.rs`. */
export type GuestActivityEvent =
	| {
			kind: 'prompt';
			sessionId: string;
			/** What the guest calls themselves, or null if they skipped the question. */
			label: string | null;
			prompt: string;
			/** The thread the turn is saved to, and its title. */
			conversationId: string;
			title: string;
	  }
	| { kind: 'admitted'; sessionId: string }
	| { kind: 'answer'; sessionId: string; text: string }
	| { kind: 'finished'; sessionId: string; failed: boolean; text: string };

/** Exported for tests. */
export function applyGuestActivity(event: GuestActivityEvent): void {
	switch (event.kind) {
		case 'prompt':
			notePrompt(event.sessionId, event.label, event.prompt);
			noteExternalConversation(event.conversationId, event.title);
			break;
		case 'admitted':
			noteAdmitted(event.sessionId);
			break;
		case 'answer':
			noteAnswer(event.sessionId, event.text);
			break;
		case 'finished':
			noteFinished(event.sessionId, event.failed ? 'failed' : 'done', event.text);
			break;
	}
}

let stop: UnlistenFn | null = null;
let starting: Promise<void> | null = null;

/**
 * Listen for what guests do. Safe to call more than once: a second call is a
 * no-op, so each event is applied once.
 */
export function startGuestActivity(): Promise<void> {
	starting ??= listen<GuestActivityEvent>('remote://activity', (event) =>
		applyGuestActivity(event.payload)
	).then((unlisten) => {
		stop = unlisten;
	});
	return starting;
}

export function stopGuestActivity(): void {
	stop?.();
	stop = null;
	starting = null;
}
