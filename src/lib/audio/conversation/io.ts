/**
 * The ears and the voice of a spoken conversation, as its controller uses
 * them: this computer's microphone and speakers in the window. A browser page
 * will have its own.
 */
import { desktopIo } from '#lib/audio/conversation/desktopIo.ts';
import type { ConversationEvent } from '#lib/ipc/gen/ConversationEvent.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';

/** One conversation's, from `start` to `stop`: not used again after that. */
export interface ConversationIo {
	/**
	 * Get ready everything that the conversation needs, and start it. `onEvent`
	 * gets this conversation's events alone, which can come before this
	 * resolves. `onDownloading` says when a model starts and stops downloading.
	 * Rejects with the reason in words. After `stop` it may do either.
	 */
	start(
		onEvent: (event: ConversationEvent) => void,
		onDownloading: (downloading: boolean) => void
	): Promise<void>;
	/** Say `text` after what has been given before. An `Error` names `id` if it can't. */
	say(id: number, text: string): void;
	/** Drop everything that has been given to `say`. */
	hush(): void;
	/** Go on with speech that the user interrupted. */
	resume(): void;
	/** The page plays sound, or has stopped. */
	hold(on: boolean): void;
	/** Give the microphone back; also during the start. */
	stop(): void;
}

/** Whether this page can hold a conversation. */
export function conversationAvailable(): boolean {
	return isTauriRuntime();
}

/** This page's, for one conversation; null when it can't hold any. */
export function conversationIo(): ConversationIo | null {
	return conversationAvailable() ? desktopIo() : null;
}
