/**
 * Where a spoken conversation's words go and whose replies it speaks: one
 * stored chat or session. It works on the store and not on a mounted composer,
 * since the view unmounts when the user leaves the tab.
 */
export interface ConversationTarget {
	/** The tab it is in. */
	readonly surface: 'chat';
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
	 * Send what was said: a new message, or steering while a turn runs. A new
	 * message resolves when its turn has ended; steering, when core has it.
	 * False when it couldn't be sent.
	 */
	send(text: string): Promise<boolean>;
	/** Stop the turn that runs. */
	cancel(): void;
	/** Bring it on screen. */
	show(): void;
	/** It no longer exists. Reactive. */
	closed(): boolean;
}
