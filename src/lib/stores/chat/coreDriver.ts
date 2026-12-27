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
import type { ChatMessage } from '#lib/api.ts';
import type { AgentStopReason, SearchStep } from '#lib/agent/turnTypes.ts';
import type { MessageStats } from '#lib/stores/chat/state.svelte.ts';
import { isSummaryMessage, remapIndexedRecords } from '#lib/agent/compaction.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { deserializeMessageContent } from '#lib/stores/db.ts';
import { errMessage } from '#lib/utils/error.ts';
import { getTool } from '#lib/agent/tools/registry/store.ts';
import { takeExternalStepArtifacts } from '#lib/stores/chat/coreStepArtifacts.ts';
import {
	registerCoreEventListener,
	registerResyncListener
} from '#lib/stores/coreEventBridge.svelte.ts';
import {
	awaitCoreTurn,
	CoreTurnLostError,
	type CoreToolStepUpdate,
	type CoreUsageUpdate
} from '#lib/stores/chat/coreTurnAwait.ts';

export {
	agentStopReason,
	awaitCoreTurn,
	CoreTurnLostError,
	type AwaitCoreTurnOptions,
	type CoreToolStepUpdate,
	type CoreUsageUpdate
} from '#lib/stores/chat/coreTurnAwait.ts';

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
		try {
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
		} catch (e) {
			// Refused before it started (busy, too long, too many): nothing
			// will end it, so it ends here.
			this.update(args.conversationId, {
				...blankCoreTurnState(),
				error: errMessage(e)
			});
			throw e;
		}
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

/** The status of a `toolStep` event that carries a running tool's progress line. */
export const CORE_STEP_PROGRESS = 'progress';

/**
 * A running tool's progress line ("Drawing… 12 s") on its step, which still
 * runs and shows it until it is done. A line for a step that has ended, or
 * that this window never saw start, changes nothing.
 */
function applyCoreStepProgress(steps: SearchStep[], step: CoreToolStepUpdate): SearchStep[] {
	const line = step.detail;
	const idx = steps.findIndex((x) => x.id === step.stepId);
	if (idx < 0 || steps[idx].status !== 'running' || !line) return steps;
	return steps.map((x, i) => (i === idx ? { ...x, installStatus: line } : x));
}

export function applyCoreToolStep(steps: SearchStep[], step: CoreToolStepUpdate): SearchStep[] {
	return step.status === CORE_STEP_PROGRESS
		? applyCoreStepProgress(steps, step)
		: applyCoreStepChange(steps, step);
}

/** A step starting, or ending with its result. */
function applyCoreStepChange(steps: SearchStep[], step: CoreToolStepUpdate): SearchStep[] {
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
	// A task core started, whose card follows it: first, as a hosted tool's is.
	const taskArtifacts =
		!isRunning && step.task
			? [{ kind: 'task' as const, taskId: step.task.taskId, label: step.task.label }]
			: [];
	const combined = [...taskArtifacts, ...extArtifacts, ...imageArtifacts];
	const artifacts = combined.length > 0 ? combined : undefined;
	const next: SearchStep = {
		id: step.stepId,
		toolName: step.toolName,
		query: coreStepLabel(step),
		status: isRunning ? 'running' : 'done',
		installStatus: undefined,
		...(isRunning || !step.detail ? {} : { result: step.detail }),
		...(step.args ? { args: step.args } : {}),
		...(artifacts ? { artifacts } : {})
	};
	return idx >= 0 ? steps.map((x, i) => (i === idx ? { ...x, ...next } : x)) : [...steps, next];
}

/** A chat's messages, and what the window keeps about each by its index. */
interface IndexedMessages {
	messages: ChatMessage[];
	messageSteps: Record<number, SearchStep[]>;
	messageStats: Record<number, MessageStats>;
	messageStops: Record<number, AgentStopReason>;
}

/**
 * Take what core saved in the chat (`saved`) as a turn ran: its summaries,
 * where they are there, and at the end the messages the turn took in, sent
 * while it ran or at a step limit. The answer is the caller's to add. Edit
 * and Retry cut the saved chat by a message's index, so the window's list has
 * to have every message the saved one does.
 */
export function adoptSaved(
	chat: IndexedMessages,
	saved: readonly { role: string; content: string }[]
): void {
	saved.forEach((row, at) => {
		if (row.role === 'user' && at === chat.messages.length) {
			const content = deserializeMessageContent(row.content);
			chat.messages = [...chat.messages, { role: 'user', content }];
			return;
		}
		const message = { role: row.role, content: row.content } as ChatMessage;
		if (!isSummaryMessage(message) || at > chat.messages.length) return;
		const here = chat.messages[at];
		if (here && isSummaryMessage(here)) return;
		const next = [...chat.messages.slice(0, at), message, ...chat.messages.slice(at)];
		chat.messageSteps = remapIndexedRecords(chat.messages, next, chat.messageSteps);
		chat.messageStats = remapIndexedRecords(chat.messages, next, chat.messageStats);
		chat.messageStops = remapIndexedRecords(chat.messages, next, chat.messageStops);
		chat.messages = next;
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
	/** The reply is read aloud (core's `spoken` request field). */
	spoken?: boolean;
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
	/** The turn took the next `count` steering messages: these, whichever page sent them. */
	onSteeringTaken?: (count: number, messages?: string[]) => void;
	/** How the turn ended: core's stop reason, or null (`agentStopReason`). */
	onComplete?: (stopReason: string | null) => void;
	/** The chat as saved, once the turn ended, failed or was stopped. */
	onSaved?: (messages: ConversationWithMessages['messages']) => void;
}): Promise<string> {
	const readSaved = async () => {
		const saved = await rpc.db_get_conversation({ id: args.conversationId }).catch(() => null);
		if (saved) args.onSaved?.(saved.messages);
		return saved;
	};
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
					deepResearch: args.deepResearch ?? null,
					...(args.spoken ? { spoken: true } : {})
				},
				desktop: args.desktop ?? null
			});
			return ack.turnId;
		},
		cancelTurn: () => rpc.chat_cancel_turn({ conversationId: args.conversationId }),
		isRunning: (turnId) => rpc.chat_turn_running({ conversationId: args.conversationId, turnId }),
		onDelta: () => {},
		onRound: (round) => args.onDelta(round.display),
		onUsage: args.onUsage,
		onToolStep: args.onToolStep,
		onContextNotice: args.onContextNotice,
		onSteeringTaken: args.onSteeringTaken,
		onComplete: args.onComplete
	}).catch(async (e: unknown) => {
		if (e instanceof CoreTurnLostError) return null;
		await readSaved();
		throw e;
	});
	const reloaded = await readSaved();
	const lastMsg = reloaded?.messages.at(-1);
	if (lastMsg?.role === 'assistant') return lastMsg.content;
	// A lost turn that saved no answer failed, or gave none.
	if (fullText === null) throw new Error('The turn ended without a saved answer.');
	return fullText;
}
