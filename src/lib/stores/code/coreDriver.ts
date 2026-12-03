/**
 * `haruspex-core` Shell & Code turn driver.
 *
 * Routes Shell (`rpc.shell_send_turn`, `rpc.shell_cancel_turn`) and Code
 * (`rpc.code_send_turn`, `rpc.code_steer_turn`, `rpc.code_cancel_turn`,
 * `rpc.code_cancel_subtask`) turns to Rust and reduces `CoreEvent` updates from
 * `coreEventBridge` into per-session live state.
 */

import type { CodeSendTurnRequest } from '#lib/ipc/gen/CodeSendTurnRequest.ts';
import type { CodeSessionRow } from '#lib/ipc/gen/CodeSessionRow.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import type { ShellSendTurnRequest } from '#lib/ipc/gen/ShellSendTurnRequest.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import {
	registerCoreEventListener,
	registerResyncListener
} from '#lib/stores/coreEventBridge.svelte.ts';
import { awaitCoreTurn } from '#lib/stores/chat/coreDriver.ts';

export interface CoreSessionTurnState {
	busy: boolean;
	streamingText: string;
	reasoningText: string;
	activeStepLabel: string | null;
	error: string | null;
}

export interface CoreShellCodeCallbacks {
	onStateChange: (sessionId: string, state: CoreSessionTurnState) => void;
	onReloadCodeSession?: (sessionId: string, row: CodeSessionRow) => void;
}

export function blankSessionTurnState(): CoreSessionTurnState {
	return {
		busy: false,
		streamingText: '',
		reasoningText: '',
		activeStepLabel: null,
		error: null
	};
}

export class CoreShellCodeDriver {
	private states = new Map<string, CoreSessionTurnState>();
	private codeSessions = new Set<string>();
	private unsubEvents: (() => void) | null = null;
	private unsubResync: (() => void) | null = null;

	constructor(private callbacks: CoreShellCodeCallbacks) {}

	start(): void {
		if (this.unsubEvents) return;
		this.unsubEvents = registerCoreEventListener((event) => this.handleEvent(event));
		this.unsubResync = registerResyncListener(() => {
			for (const sessionId of this.codeSessions) {
				void this.reloadCodeSession(sessionId);
			}
		});
	}

	stop(): void {
		this.unsubEvents?.();
		this.unsubResync?.();
		this.unsubEvents = null;
		this.unsubResync = null;
	}

	getState(sessionId: string): CoreSessionTurnState {
		return this.states.get(sessionId) ?? blankSessionTurnState();
	}

	async sendShellTurn(req: ShellSendTurnRequest): Promise<string> {
		this.update(req.sessionId, {
			busy: true,
			streamingText: '',
			reasoningText: '',
			activeStepLabel: null,
			error: null
		});
		const ack = await rpc.shell_send_turn({ req });
		return ack.turnId;
	}

	cancelShellTurn(sessionId: string): Promise<boolean> {
		return rpc.shell_cancel_turn({ sessionId });
	}

	async sendCodeTurn(req: CodeSendTurnRequest): Promise<string> {
		this.codeSessions.add(req.sessionId);
		this.update(req.sessionId, {
			busy: true,
			streamingText: '',
			reasoningText: '',
			activeStepLabel: null,
			error: null
		});
		const ack = await rpc.code_send_turn({ req });
		return ack.turnId;
	}

	steerCodeTurn(sessionId: string, message: string): Promise<boolean> {
		return rpc.code_steer_turn({ sessionId, message });
	}

	cancelCodeTurn(sessionId: string): Promise<boolean> {
		return rpc.code_cancel_turn({ sessionId });
	}

	cancelCodeSubtask(subtaskId: string): Promise<boolean> {
		return rpc.code_cancel_subtask({ subtaskId });
	}

	async reloadCodeSession(sessionId: string): Promise<void> {
		if (!this.callbacks.onReloadCodeSession) return;
		try {
			const row = await rpc.code_session_load({ id: sessionId });
			if (row) this.callbacks.onReloadCodeSession(sessionId, row);
		} catch {
			// Session may have been deleted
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
			case 'turnComplete': {
				const cur = this.getState(event.session_id);
				this.update(event.session_id, {
					...cur,
					busy: false,
					activeStepLabel: null
				});
				if (this.codeSessions.has(event.session_id)) {
					void this.reloadCodeSession(event.session_id);
				}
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

	private update(sessionId: string, next: CoreSessionTurnState): void {
		this.states.set(sessionId, next);
		this.callbacks.onStateChange(sessionId, next);
	}
}

export async function runLiveCoreCodeTurn(
	host: {
		id: string;
		root: string;
		effort?: string | null;
		live: { streamingContent: string };
		messages: Array<{ role: string; content: unknown }>;
	},
	signal: AbortSignal
): Promise<void> {
	const last = host.messages.at(-1);
	const content = last && typeof last.content === 'string' ? last.content : '';
	const streamed = await awaitCoreTurn({
		sessionId: host.id,
		signal,
		startTurn: async () => {
			const ack = await rpc.code_send_turn({
				req: {
					sessionId: host.id,
					repoRoot: host.root,
					content,
					thinkingEnabled: null,
					reasoningEffort: host.effort ?? null
				}
			});
			return ack.turnId;
		},
		cancelTurn: () => rpc.code_cancel_turn({ sessionId: host.id }),
		onDelta: (full) => {
			host.live.streamingContent = full;
		}
	});
	if (streamed) {
		host.messages = [...host.messages, { role: 'assistant', content: streamed }];
	}
}
