/**
 * The ears and the voice of a spoken conversation, as its controller uses
 * them: this computer's microphone and speakers in the window, and in a
 * browser the page's own, with the engine at the other end of a socket.
 */
import { browserCanTalk, browserIo } from '#lib/audio/conversation/browserIo.ts';
import { desktopIo } from '#lib/audio/conversation/desktopIo.ts';
import type { ConversationEvent } from '#lib/ipc/gen/ConversationEvent.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';

/** What the controller is told: the engine's events, and in a browser those of the way to it. */
export type IoEvent =
	| ConversationEvent
	/**
	 * The connection was lost, and with it the engine and all that it was given.
	 * Orders do nothing until `Started` comes again, from a new engine. `late`
	 * when it was found out only after a silence.
	 */
	| { type: 'Lost'; late: boolean }
	/** It is over, and why, in words for the user. */
	| { type: 'Ended'; why: string };

/** One conversation's, from `start` to `stop`: not used again after that. */
export interface ConversationIo {
	/**
	 * Get ready everything that the conversation needs, and start it. `onEvent`
	 * gets this conversation's events alone, which can come before this
	 * resolves. `onDownloading` says when a model starts and stops downloading.
	 * Rejects with the reason in words. After `stop` it may do either.
	 */
	start(
		onEvent: (event: IoEvent) => void,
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
	return isTauriRuntime() || browserCanTalk();
}

/** This page's, for one conversation; null when it can't hold any. */
export function conversationIo(): ConversationIo | null {
	if (isTauriRuntime()) return desktopIo();
	return browserCanTalk() ? browserIo() : null;
}
