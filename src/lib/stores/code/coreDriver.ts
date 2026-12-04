/**
 * `haruspex-core` Shell & Code turn driver.
 *
 * Routes Shell (`rpc.shell_send_turn`, `rpc.shell_cancel_turn`) and Code
 * (`rpc.code_send_turn`, `rpc.code_steer_turn`, `rpc.code_cancel_turn`,
 * `rpc.code_cancel_subtask`) turns to Rust and reduces `CoreEvent` updates from
 * `coreEventBridge` into per-session live state.
 */

import type { SearchStep } from '#lib/agent/loop.ts';
import type { CodeSendTurnRequest } from '#lib/ipc/gen/CodeSendTurnRequest.ts';
import type { CodeSessionRow } from '#lib/ipc/gen/CodeSessionRow.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import type { ShellSendTurnRequest } from '#lib/ipc/gen/ShellSendTurnRequest.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import {
	registerCoreEventListener,
	registerResyncListener
} from '#lib/stores/coreEventBridge.svelte.ts';
import { registerSessionCheckpointHandler } from '#lib/agent/loop/checkpointGate.ts';
import type { CheckpointDecision, CheckpointEvent } from '#lib/agent/loop/checkpoint.ts';
import { applyCoreToolStep, awaitCoreTurn } from '#lib/stores/chat/coreDriver.ts';
import { getSettings } from '#lib/stores/settings.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import { shellProject } from '#lib/skills/project.ts';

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

function appendCoreCodeResult(
	host: {
		searchSteps?: SearchStep[];
		messageSteps?: Record<number, SearchStep[]>;
		messages: Array<{
			role: string;
			content: unknown;
			tool_calls?: unknown[];
			tool_call_id?: string;
		}>;
	},
	streamed: string
): void {
	const done = (host.searchSteps ?? []).filter((st) => st.status === 'done');
	const appended: Array<{
		role: string;
		content: unknown;
		tool_calls?: unknown[];
		tool_call_id?: string;
	}> = [];
	if (done.length > 0) {
		appended.push({
			role: 'assistant',
			content: '',
			tool_calls: done.map((st, idx) => ({
				id: st.id || `call_${idx}`,
				type: 'function',
				function: { name: st.toolName, arguments: '{}' }
			}))
		});
		for (let idx = 0; idx < done.length; idx++) {
			const st = done[idx];
			appended.push({
				role: 'tool',
				tool_call_id: st.id || `call_${idx}`,
				content: st.result ?? ''
			});
		}
	}
	if (streamed || appended.length > 0) {
		const finalIdx = host.messages.length + appended.length;
		if (done.length > 0 && host.messageSteps) {
			host.messageSteps[finalIdx] = done;
		}
		host.searchSteps = [];
		if (streamed) appended.push({ role: 'assistant', content: streamed });
		host.messages = [...host.messages, ...appended];
	}
}

export async function runLiveCoreCodeTurn(
	host: {
		id: string;
		root: string;
		readOnly?: boolean;
		effort?: string | null;
		live: { streamingContent: string };
		searchSteps?: SearchStep[];
		messageSteps?: Record<number, SearchStep[]>;
		usage?: { promptTokens: number; completionTokens: number; contextSize: number } | null;
		checkpointGate?: {
			prompt(event: CheckpointEvent, signal?: AbortSignal): Promise<CheckpointDecision>;
		};
		messages: Array<{
			role: string;
			content: unknown;
			tool_calls?: unknown[];
			tool_call_id?: string;
		}>;
	},
	signal: AbortSignal
): Promise<void> {
	// Ask the user to trust any repo AGENTS.md / project skills before starting the turn.
	await shellProject(host.root).catch(() => null);
	if (signal.aborted) return;

	const last = host.messages.at(-1);
	const content = last && typeof last.content === 'string' ? last.content : '';
	const history = host.messages
		.slice(0, -1)
		.filter((m) => (m.role === 'user' || m.role === 'assistant') && typeof m.content === 'string')
		.map((m) => ({ role: m.role, content: m.content as string }));
	const s = getSettings();
	const ctxSize = resolveBackendDescriptor().contextSize;
	const unregisterCheckpoint = host.checkpointGate
		? registerSessionCheckpointHandler(host.id, (event) =>
				host.checkpointGate!.prompt(event, signal)
			)
		: () => {};
	let streamed: string;
	try {
		streamed = await awaitCoreTurn({
			sessionId: host.id,
			signal,
			startTurn: async () => {
				const ack = await rpc.code_send_turn({
					req: {
						sessionId: host.id,
						repoRoot: host.root,
						content,
						thinkingEnabled: s.thinkingEnabled ?? null,
						reasoningEffort: host.effort ?? s.reasoningEffort ?? null,
						history,
						readOnly: Boolean(host.readOnly),
						customInstructions: s.codeCustomSystemPrompt?.trim() || null,
						maxIterations: s.codeMaxIterationsEnabled ? s.codeMaxIterations : null
					}
				});
				return ack.turnId;
			},
			cancelTurn: () => rpc.code_cancel_turn({ sessionId: host.id }),
			onDelta: (full) => {
				host.live.streamingContent = full;
			},
			onToolStep: (step) => {
				if (host.searchSteps) {
					host.searchSteps = applyCoreToolStep(host.searchSteps, step);
				}
			},
			onUsage: (u) => {
				host.usage = {
					promptTokens: u.promptTokens,
					completionTokens: u.completionTokens,
					contextSize: ctxSize
				};
			}
		});
	} finally {
		unregisterCheckpoint();
	}
	appendCoreCodeResult(host, streamed);
}
