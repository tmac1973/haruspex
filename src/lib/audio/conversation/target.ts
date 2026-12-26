import type { CheckpointDecision, CheckpointEvent } from '#lib/agent/turnTypes.ts';

/** Why there is no conversation with what runs on another computer. */
export const ELSEWHERE = "Conversation works with this computer's sessions.";

/**
 * Where a spoken conversation's words go and whose replies it speaks: one
 * stored chat or session. It works on the store and not on a mounted composer,
 * since the view unmounts when the user leaves the tab.
 */
export interface ConversationTarget {
	/** The tab it is in. */
	readonly surface: 'chat' | 'shell' | 'code' | 'notebook';
	/** Its id within the surface, which stays the same. */
	readonly key: string;
	/** Its id in core's turn events. Asked for on each event, since it can change. */
	sessionId(): string;
	/** What the user calls it. */
	label(): string;
	/** A turn runs, or a message waits to start one. Reactive. */
	busy(): boolean;
	/**
	 * The last message sent there was said aloud in this conversation, so its
	 * reply is spoken. A typed message makes it false at once. Still true when
	 * the event that ends the turn comes.
	 */
	spoken(): boolean;
	/**
	 * The turn that runs opened with words said aloud, so core was told to write
	 * its reply to be heard. Not so for a typed message that speech steers, or a
	 * turn that the session started by itself.
	 */
	aloud(): boolean;
	/** Why nothing can be sent there now, as its composer says it, or null. */
	blocked(): string | null;
	/**
	 * Send what was said: a new message, or steering while a turn runs. A new
	 * message resolves when its turn has ended; steering, when core has it.
	 * False when it couldn't be sent. What `interrupts` was said over the reply:
	 * an answer that is still being written ends there, and the words are the
	 * next message.
	 */
	send(text: string, interrupts?: boolean): Promise<boolean>;
	/** Stop the turn that runs. */
	cancel(): void;
	/** The turn waits at a step limit, or because it may be stuck. Reactive. */
	checkpoint(): CheckpointEvent | null;
	/** Answer that wait. */
	resolveCheckpoint(decision: CheckpointDecision): void;
	/** Bring it on screen. */
	show(): void;
	/** It no longer exists. Reactive. */
	closed(): boolean;
}
