/**
 * `haruspex-core` Chat & Notebook turn driver.
 *
 * Dispatches Chat and Notebook turns to `rpc.chat_*` / `rpc.notebook_chat_send`
 * and reduces `CoreEvent` frames from `coreEventBridge` into live per-session
 * streaming state. Reloads full persisted history from `rpc.db_get_conversation`
 * on turn completion or `ResyncRequired`.
 */

import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import type { ConversationWithMessages } from '#lib/ipc/gen/ConversationWithMessages.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import {
	registerCoreEventListener,
	registerResyncListener
} from '#lib/stores/coreEventBridge.svelte.ts';

export interface CoreTurnState {
	busy: boolean;
	streamingText: string;
	reasoningText: string;
	activeStepLabel: string | null;
	contextNotice: string | null;
	error: string | null;
}

export interface CoreChatDriverCallbacks {
	onStateChange: (sessionId: string, state: CoreTurnState) => void;
	onReloadConversation: (sessionId: string, data: ConversationWithMessages) => void;
}

export function blankCoreTurnState(): CoreTurnState {
	return {
		busy: false,
		streamingText: '',
		reasoningText: '',
		activeStepLabel: null,
		contextNotice: null,
		error: null
	};
}

export class CoreChatDriver {
	private states = new Map<string, CoreTurnState>();
	private unsubEvents: (() => void) | null = null;
	private unsubResync: (() => void) | null = null;

	constructor(private callbacks: CoreChatDriverCallbacks) {}

	start(): void {
		if (this.unsubEvents) return;
		this.unsubEvents = registerCoreEventListener((event) => this.handleEvent(event));
		this.unsubResync = registerResyncListener(() => {
			for (const sessionId of this.states.keys()) {
				void this.reload(sessionId);
			}
		});
	}

	stop(): void {
		this.unsubEvents?.();
		this.unsubResync?.();
		this.unsubEvents = null;
		this.unsubResync = null;
	}

	getState(sessionId: string): CoreTurnState {
		return this.states.get(sessionId) ?? blankCoreTurnState();
	}

	async sendChatTurn(args: {
		conversationId: string;
		content: string;
		workdir?: string | null;
		thinkingEnabled?: boolean | null;
		reasoningEffort?: string | null;
		customInstructions?: string | null;
	}): Promise<string> {
		this.update(args.conversationId, {
			busy: true,
			streamingText: '',
			reasoningText: '',
			activeStepLabel: null,
			contextNotice: null,
			error: null
		});
		const ack = await rpc.chat_send_turn({
			req: {
				conversationId: args.conversationId,
				content: args.content,
				workdir: args.workdir ?? null,
				thinkingEnabled: args.thinkingEnabled ?? null,
				reasoningEffort: args.reasoningEffort ?? null,
				customInstructions: args.customInstructions ?? null
			}
		});
		return ack.turnId;
	}

	async sendNotebookTurn(notebookId: string, content: string): Promise<string> {
		const sessionId = `notebook-${notebookId}`;
		this.update(sessionId, {
			busy: true,
			streamingText: '',
			reasoningText: '',
			activeStepLabel: null,
			contextNotice: null,
			error: null
		});
		const ack = await rpc.notebook_chat_send({ notebookId, content });
		return ack.turnId;
	}

	steerChatTurn(conversationId: string, message: string): Promise<boolean> {
		return rpc.chat_steer_turn({ conversationId, message });
	}

	cancelChatTurn(conversationId: string): Promise<boolean> {
		return rpc.chat_cancel_turn({ conversationId });
	}

	async compactChat(conversationId: string): Promise<string> {
		const summary = await rpc.chat_compact({ conversationId });
		await this.reload(conversationId);
		return summary;
	}

	async reload(sessionId: string): Promise<void> {
		try {
			const conv = await rpc.db_get_conversation({ id: sessionId });
			this.callbacks.onReloadConversation(sessionId, conv);
		} catch {
			// Conversation may not exist yet or may have been deleted.
		}
	}

	handleEvent(event: CoreEvent): void {
		switch (event.type) {
			case 'tokenDelta': {
				const cur = this.getState(event.session_id);
				this.update(event.session_id, {
					...cur,
					busy: true,
					streamingText: cur.streamingText + event.delta
				});
				break;
			}
			case 'reasoningDelta': {
				const cur = this.getState(event.session_id);
				this.update(event.session_id, {
					...cur,
					busy: true,
					reasoningText: cur.reasoningText + event.delta
				});
				break;
			}
			case 'toolStep': {
				const cur = this.getState(event.session_id);
				this.update(event.session_id, {
					...cur,
					busy: true,
					activeStepLabel: event.label ?? event.tool_name
				});
				break;
			}
			case 'contextManaged': {
				const cur = this.getState(event.session_id);
				this.update(event.session_id, { ...cur, contextNotice: event.detail });
				break;
			}
			case 'turnComplete': {
				const cur = this.getState(event.session_id);
				this.update(event.session_id, {
					...cur,
					busy: false,
					activeStepLabel: null
				});
				void this.reload(event.session_id);
				break;
			}
			case 'turnError': {
				const cur = this.getState(event.session_id);
				this.update(event.session_id, {
					...cur,
					busy: false,
					activeStepLabel: null,
					error: event.message
				});
				break;
			}
			default:
				break;
		}
	}

	private update(sessionId: string, next: CoreTurnState): void {
		this.states.set(sessionId, next);
		this.callbacks.onStateChange(sessionId, next);
	}
}
