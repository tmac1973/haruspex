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
import type { DesktopTurnOptions } from '#lib/ipc/gen/DesktopTurnOptions.ts';
import type { AgentStopReason, SearchStep } from '#lib/agent/loop.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { getTool } from '#lib/agent/tools/registry/store.ts';
import { CoreTurnStream, type CoreRoundText } from '#lib/stores/chat/coreStream.ts';
import {
	registerCoreEventListener,
	registerResyncListener
} from '#lib/stores/coreEventBridge.svelte.ts';

type StepArtifacts = NonNullable<SearchStep['artifacts']>;
const pendingExternalArtifacts = new Map<string, StepArtifacts[]>();

/**
 * Stash rich artifacts (e.g. background TaskCard progress meters from
 * `generate_video` / `generate_image` / `generate_music`) produced by Desktop
 * WebView external tools so `applyCoreToolStep` renders them inline.
 */
export function recordExternalStepArtifacts(toolName: string, artifacts: StepArtifacts): void {
	const queue = pendingExternalArtifacts.get(toolName) ?? [];
	queue.push(artifacts);
	pendingExternalArtifacts.set(toolName, queue);
}

function takeExternalStepArtifacts(toolName: string): StepArtifacts | undefined {
	const queue = pendingExternalArtifacts.get(toolName);
	if (!queue || queue.length === 0) return undefined;
	const next = queue.shift();
	if (queue.length === 0) pendingExternalArtifacts.delete(toolName);
	return next;
}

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

export interface CoreToolStepUpdate {
	stepId: string;
	toolName: string;
	status: string;
	label: string | null;
	detail: string | null;
	images?: string[] | null;
}

function mimeFromDataUrl(dataUrl: string): string {
	const match = /^data:([^;,]+)[;,]/.exec(dataUrl);
	return match?.[1] ?? 'image/png';
}

/**
 * What a step says it does. Core labels the tools it knows from their
 * arguments and gives any other its bare name; for those (an MCP server's
 * tools, the ones this window hosts) the window's own label is better: an
 * MCP tool's names its server.
 */
function coreStepLabel(step: CoreToolStepUpdate): string {
	if (step.label && step.label !== step.toolName) return step.label;
	return getTool(step.toolName)?.displayLabel({}) ?? step.toolName;
}

export function applyCoreToolStep(steps: SearchStep[], step: CoreToolStepUpdate): SearchStep[] {
	const idx = steps.findIndex((x) => x.id === step.stepId);
	const isRunning = step.status === 'running';
	const imageArtifacts =
		!isRunning && step.images && step.images.length > 0
			? step.images.map((dataUrl, i) => ({
					kind: 'image' as const,
					mime: mimeFromDataUrl(dataUrl),
					dataUrl,
					alt: `plot ${i + 1}`
				}))
			: [];
	const extArtifacts = !isRunning ? (takeExternalStepArtifacts(step.toolName) ?? []) : [];
	const combined = [...extArtifacts, ...imageArtifacts];
	const artifacts = combined.length > 0 ? combined : undefined;
	const next: SearchStep = {
		id: step.stepId,
		toolName: step.toolName,
		query: coreStepLabel(step),
		status: isRunning ? 'running' : 'done',
		...(isRunning || !step.detail ? {} : { result: step.detail }),
		...(artifacts ? { artifacts } : {})
	};
	return idx >= 0 ? steps.map((x, i) => (i === idx ? { ...x, ...next } : x)) : [...steps, next];
}

export interface CoreUsageUpdate {
	promptTokens: number;
	completionTokens: number;
	totalTokens: number;
}

export interface AwaitCoreTurnOptions {
	sessionId: string;
	signal: AbortSignal;
	startTurn: () => Promise<string>;
	cancelTurn: () => Promise<boolean>;
	onDelta: (fullText: string) => void;
	/**
	 * The model call in flight, apart from the calls before it: each new tool
	 * round starts it again. For a view that places a round's text with the
	 * steps it led to, where `onDelta` runs every round together.
	 */
	onRound?: (round: CoreRoundText) => void;
	onReasoningDelta?: (delta: string) => void;
	onUsage?: (usage: CoreUsageUpdate) => void;
	onStep?: (label: string | null) => void;
	onToolStep?: (step: CoreToolStepUpdate) => void;
	onContextNotice?: (detail: string) => void;
	/**
	 * The turn ended: why core stopped it (`agentStopReason` reads it), or
	 * null when the model finished on its own.
	 */
	onComplete?: (stopReason: string | null) => void;
}

/**
 * What a core turn's stop reason means to a view: the step limit, an early
 * stop (stuck, or a tool call the server kept refusing), or null when the
 * model finished on its own.
 */
export function agentStopReason(core: string | null | undefined): AgentStopReason | null {
	if (!core) return null;
	if (core === 'max_iterations') return 'max_iterations';
	if (core.startsWith('stuck') || core.startsWith('tool_call_rejected')) return 'forced_stop';
	return null;
}

function toCoreToolStepUpdate(event: Extract<CoreEvent, { type: 'toolStep' }>): CoreToolStepUpdate {
	return {
		stepId: event.step_id,
		toolName: event.tool_name,
		status: event.status,
		label: event.label ?? null,
		detail: event.detail ?? null,
		images: event.images ?? null
	};
}

/** The streamed text of an event, kept in `acc`. False for any other event. */
function applyTextEvent(
	event: CoreEvent,
	opts: AwaitCoreTurnOptions,
	acc: CoreTurnStream
): boolean {
	if (event.type === 'tokenDelta') acc.text(event.delta);
	else if (event.type === 'reasoningDelta') {
		opts.onReasoningDelta?.(event.delta);
		acc.reasoning(event.delta);
	} else if (event.type === 'toolRoundStart') {
		acc.newRound();
		opts.onRound?.(acc.round);
		return true;
	} else return false;
	opts.onDelta(acc.display);
	opts.onRound?.(acc.round);
	return true;
}

function applyStreamEvent(
	event: CoreEvent,
	opts: AwaitCoreTurnOptions,
	acc: CoreTurnStream
): 'done' | string | null {
	if (applyTextEvent(event, opts, acc)) return null;
	if (event.type === 'usageUpdate') {
		opts.onUsage?.({
			promptTokens: event.prompt_tokens,
			completionTokens: event.completion_tokens,
			totalTokens: event.total_tokens
		});
		return null;
	}
	if (event.type === 'toolStep') {
		opts.onStep?.(event.label ?? event.tool_name);
		opts.onToolStep?.(toCoreToolStepUpdate(event));
		return null;
	}
	if (event.type === 'contextManaged') {
		opts.onContextNotice?.(event.detail);
		return null;
	}
	if (event.type === 'turnComplete') {
		opts.onComplete?.(event.stop_reason ?? null);
		return 'done';
	}
	if (event.type === 'turnError') return event.message;
	return null;
}

/**
 * Execute a single Rust-core turn and resolve when `turnComplete` or
 * `turnError` arrives on `coreEventBridge` (forwarding `signal` aborts).
 */
export async function awaitCoreTurn(opts: AwaitCoreTurnOptions): Promise<string> {
	const acc = new CoreTurnStream();
	const onAbort = () => {
		void opts.cancelTurn().catch(() => {});
	};
	opts.signal.addEventListener('abort', onAbort, { once: true });

	return new Promise<string>((resolve, reject) => {
		let settled = false;
		const cleanup = () => {
			unsub();
			opts.signal.removeEventListener('abort', onAbort);
		};
		const unsub = registerCoreEventListener((event) => {
			if (settled || !('session_id' in event) || event.session_id !== opts.sessionId) return;
			const outcome = applyStreamEvent(event, opts, acc);
			if (outcome === 'done') {
				settled = true;
				cleanup();
				resolve(acc.fullText);
			} else if (outcome !== null) {
				settled = true;
				cleanup();
				reject(new Error(outcome));
			}
		});
		void opts.startTurn().catch((err) => {
			if (!settled) {
				settled = true;
				cleanup();
				reject(err);
			}
		});
	});
}

export async function runLiveCoreChatTurn(args: {
	conversationId: string;
	content: string;
	images?: string[];
	workdir: string | null;
	thinkingEnabled: boolean | null;
	reasoningEffort: string | null;
	customInstructions: string | null;
	maxIterations?: number | null;
	deepResearch?: boolean;
	/** What this window decides for the turn (`#lib/delegates/hostedTools.ts`). */
	desktop?: DesktopTurnOptions | null;
	signal: AbortSignal;
	/**
	 * The model call in flight, as a stream shows it: empty when a new one
	 * starts. A call that led to tools is the window's working, not its
	 * answer, so Chat shows each one only while it streams, as its own loop
	 * did; the answer is the last.
	 */
	onDelta: (text: string) => void;
	onUsage?: (usage: CoreUsageUpdate) => void;
	onToolStep?: (step: CoreToolStepUpdate) => void;
	onContextNotice: (detail: string) => void;
	/** How the turn ended: core's stop reason, or null (`agentStopReason`). */
	onComplete?: (stopReason: string | null) => void;
}): Promise<string> {
	const fullText = await awaitCoreTurn({
		sessionId: args.conversationId,
		signal: args.signal,
		startTurn: async () => {
			const ack = await rpc.chat_send_turn({
				req: {
					conversationId: args.conversationId,
					content: args.content,
					workdir: args.workdir,
					thinkingEnabled: args.thinkingEnabled,
					reasoningEffort: args.reasoningEffort,
					customInstructions: args.customInstructions,
					images: args.images && args.images.length > 0 ? args.images : null,
					maxIterations: args.maxIterations ?? null,
					deepResearch: args.deepResearch ?? null
				},
				desktop: args.desktop ?? null
			});
			return ack.turnId;
		},
		cancelTurn: () => rpc.chat_cancel_turn({ conversationId: args.conversationId }),
		onDelta: () => {},
		onRound: (round) => args.onDelta(round.display),
		onUsage: args.onUsage,
		onToolStep: args.onToolStep,
		onContextNotice: args.onContextNotice,
		onComplete: args.onComplete
	});
	const reloaded = await rpc.db_get_conversation({ id: args.conversationId }).catch(() => null);
	const lastMsg = reloaded?.messages.at(-1);
	return lastMsg?.role === 'assistant' ? lastMsg.content : fullText;
}
