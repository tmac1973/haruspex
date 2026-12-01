/**
 * The agent loop's per-turn context: `LoopContext`, built once from the
 * public options, `LoopState`, and the response-length and in-loop trim
 * policies that resolve into it.
 */

import type { BackendOverride, ChatMessage, ToolDefinition } from '#lib/api.ts';
import type { PendingImage, ToolContext } from '#lib/agent/tools/index.ts';
import { getSettings, type SamplingParams } from '#lib/stores/settings.ts';
import { LOAD_TOOLS } from '#lib/agent/tools/_deferred.ts';
import { readableSkills, resolveTurnTools } from '#lib/agent/loop/turnTools.ts';
import { archiveFor, type RecallArchive } from '#lib/agent/recallArchive.ts';
import { familyResult, loadedFamilies } from '#lib/agent/tools/_deferredLoaded.ts';
import type { DeferredFamily } from '#lib/agent/tools/types.ts';
import { resolveBackendDescriptor, type BackendDescriptor } from '#lib/inference/descriptor.ts';
import { loadedSkillNames } from '#lib/skills/content.ts';
import { coveredTools } from '#lib/skills/turn.ts';
import type { AgentLoopOptions } from '#lib/agent/loop.ts';
import type { HeldSlot } from '#lib/agent/inferenceQueue.svelte.ts';
import { splitAttachedAudio } from '#lib/audio/attached.ts';
import { StucknessState, type StuckEvent } from '#lib/agent/loop/stuckness.ts';

// Trim older tool results when the prompt about to be sent crosses this
// fraction of the window. Lower than the conversation-level compaction
// threshold (0.8) so we act before a single deep-research turn can blow context.
const IN_LOOP_TRIM_THRESHOLD = 0.7;
// ...and trim down to this one. The gap is the hysteresis: a trim rewrites an
// early message, and the next call reads everything after it again (on the
// hybrid Qwen models, everything after the system prompt: 20-45K tokens, half
// a minute or more locally). Trimming back to the threshold itself meant the
// next read crossed it again — seven trims in one live Code turn (#1022).
const IN_LOOP_TRIM_TARGET = 0.55;

/** The audio-cache hashes of the files attached to the newest user message that has any. */
export function latestUserAudio(messages: ChatMessage[]): string[] {
	for (let i = messages.length - 1; i >= 0; i--) {
		const m = messages[i];
		if (m.role !== 'user') continue;
		const text =
			typeof m.content === 'string'
				? m.content
				: m.content.flatMap((p) => (p.type === 'text' ? [p.text] : [])).join('\n');
		const hashes = splitAttachedAudio(text).audio.map((a) => a.hash);
		if (hashes.length) return hashes;
	}
	return [];
}

/** The data URLs of the pictures in the newest user message that has any. */
export function latestUserImages(messages: ChatMessage[]): string[] {
	for (let i = messages.length - 1; i >= 0; i--) {
		const m = messages[i];
		if (m.role !== 'user' || typeof m.content === 'string') continue;
		const urls = m.content.flatMap((p) => (p.type === 'image_url' ? [p.image_url.url] : []));
		if (urls.length) return urls;
	}
	return [];
}

/**
 * The token budget the in-loop trim should aim at, or null when no trim is
 * warranted for this call.
 *
 * Split out so the policy is testable without driving a whole agent loop —
 * and because the policy is the part that went wrong, twice. The trim first
 * had no target: crossing the threshold stubbed every eligible tool result at
 * once, which on a long coding turn discards the files the turn is working
 * from. Then it aimed AT the threshold, which kept the freed space small but
 * trimmed again on nearly every read. IN_LOOP_TRIM_TARGET sits between.
 */
export function inLoopTrimBudget(contextSize: number, promptTokens: number): number | null {
	if (contextSize <= 0) return null;
	if (promptTokens / contextSize < IN_LOOP_TRIM_THRESHOLD) return null;
	return Math.floor(contextSize * IN_LOOP_TRIM_TARGET);
}
// Where a round's recalls aim: a little under IN_LOOP_TRIM_THRESHOLD. Aimed
// at the threshold itself, three pages filled the room to 70.4% in a live run and the
// trim fired anyway: the round's results carry per-message overhead and the
// estimate is only an estimate (#1022).
const RECALL_CEILING = 0.65;

/**
 * The room a tool round's `recall_result` calls have, in (calibrated) tokens:
 * what is left below `RECALL_CEILING`, a little under the trim threshold, with
 * the prompt at `promptTokens`. Recalls past it set off the next trim, which
 * stubs them again before the model reads them. No cap when the window size
 * is unknown.
 */
export function recallRoom(contextSize: number, promptTokens: number): number {
	if (contextSize <= 0) return Infinity;
	const ceiling = Math.floor(contextSize * RECALL_CEILING);
	return Math.max(0, ceiling - promptTokens);
}

// Last-resort per-call output cap, used only if the settings store can't be
// read. The operative values come from Settings → Inference → Model defaults,
// resolved per turn by `resolveMaxResponseTokens` below.
const AGENT_LOOP_MAX_TOKENS = 8192;

/**
 * Outcome of one iteration body. The driver in `runAgentLoop` reads
 * this to decide whether to loop again, fall through to the
 * max-iterations final synthesis, or simply return because the
 * iteration already streamed the final answer.
 */
export type IterationOutcome = 'continue' | 'break' | 'complete';

/**
 * Per-turn state that needs to survive across iterations. NudgeState
 * owns nudge counters; this struct adds two mutable flags:
 *  - `usedTools`: whether the model has actually called any tool yet,
 *    which gates the post-tools final-synthesis branches.
 *  - `allWebReadsBlocked`: set fresh each iteration — true when the
 *    iteration did nothing but web reads (fetch/research/search) that
 *    were ALL externally blocked (403, bot detection, paywall, rate
 *    limit). The driver reads this to grant a bounded "free" retry so a
 *    blocked page doesn't burn the turn budget.
 */
export class LoopState {
	usedTools = false;
	allWebReadsBlocked = false;
	/**
	 * Set fresh each iteration — true when the model had finished but queued
	 * steering kept the turn going. The driver doesn't charge that iteration
	 * to the budget.
	 */
	steeringContinue = false;
	/** Per-turn cross-tool stuckness / doom-loop detector. */
	stuckness = new StucknessState();
	/** Set when an iteration broke due to stuckness (read by the driver). */
	stuckEvent: StuckEvent | null = null;
}

/**
 * Loop-wide context. Built once at the top of `runAgentLoop` and
 * passed to every iteration. Captures the options destructure, the
 * filtered tool list, the per-turn pending-image buffer, and the
 * per-turn files-written set used by the file-conflict modal.
 */
export interface LoopContext {
	messages: ChatMessage[];
	tools: ToolDefinition[];
	/**
	 * The families this turn lists but does not send (`splitTurnTools`);
	 * undefined when deferred loading is off for it.
	 */
	deferredTools?: DeferredFamily[];
	signal?: AbortSignal;
	/** The turn's inference slot, given back while long tools run (`executeToolCalls`). */
	slot?: HeldSlot;
	workingDir: string | null;
	contextSize: number;
	deepResearch: boolean;
	shellMode: boolean;
	codeMode: boolean;
	codeAutoApprove: boolean;
	/** True when a live user can answer interactive tools (ask_user_question). */
	interactive: boolean;
	conversationId?: string;
	/** A notebook's own chat. See `ToolContext.notebookChat`. */
	notebookChat?: ToolContext['notebookChat'];
	/** Alternate route to a human for `ask_user_question`. See `ToolContext.askUser`. */
	askUser?: ToolContext['askUser'];
	/** The turn's skills, with those already in the conversation. */
	skills: ToolContext['skills'];
	/** Confine file writes to this dir (relative to workingDir); null = no extra limit. */
	writeRoot: string | null;
	writablePaths?: string[];
	/** Per-turn reasoning override; null = use the global thinkingEnabled. */
	thinkingEnabled: boolean | null;
	/** Per-turn reasoning effort; null = use the global reasoningEffort. */
	reasoningEffort: string | null;
	/** Where sampling values come from; see SamplingOptions. */
	samplingSource: 'server' | 'profile' | 'custom';
	/** Values for samplingSource 'custom'; ignored otherwise. */
	samplingParams: SamplingParams | null;
	/**
	 * The turn's response ceiling: the most any one call may write. A call is
	 * sent less when the prompt leaves less room (`fitForCall`).
	 */
	maxResponseTokens: number;
	/** The room the turn's calls got for a response; see `ResponseRoom`. */
	responseRoom: ResponseRoom;
	/** Results the fit trimmed, for `recall_result`; set when the turn offers it. */
	recallArchive?: RecallArchive;
	shellCwd: string | null;
	shellSessionId: number | null;
	codeSessionId?: string;
	jobRunId?: number;
	shellSandbox?: ToolContext['shellSandbox'];
	requester?: ToolContext['requester'];
	codeReadOnly: boolean;
	codeRemote: boolean;
	codeWriteGuard?: ToolContext['codeWriteGuard'];
	codeEffort: string | null;
	codeMcpServers: string[] | null;
	toolAllowlist?: ReadonlySet<string>;
	subtask?: ToolContext['subtask'];
	subtasksStartedThisTurn: { count: number };
	/** How many `haruspex_feedback` reports this turn has made (capped). */
	feedbackThisTurn: { count: number };
	wslDistro: string | null;
	expectsFileOutput: boolean;
	pendingImages: PendingImage[];
	/**
	 * Steering went in before the next model call, which was asked to answer
	 * it in a sentence (see `steeringNote`). Taken by that call's iteration.
	 */
	steeringReplyDue?: boolean;
	/** See `ToolContext.userImages`. */
	userImages: string[];
	/** See `ToolContext.userAudio`. */
	userAudio: string[];
	filesWrittenThisTurn: Set<string>;
	filesRewritableThisTurn: Set<string>;
	/** Iteration budget for this turn; null = unlimited. */
	maxIterations: number | null;
	/** Tool the turn must finish with; forced via tool_choice. null = none. */
	forceFinalTool: string | null;
	/** Remote backend override for every model call this turn; null = Settings. */
	backend: BackendOverride | null;
	/**
	 * The backend this turn talks to, resolved ONCE at turn start (from the
	 * override when present, else Settings). All per-call capability decisions
	 * — sampling profile, chat_template_kwargs, OpenRouter reasoning — read
	 * this instead of re-deriving from settings mode strings.
	 */
	descriptor: BackendDescriptor;
	options: AgentLoopOptions;
}

/**
 * Add a message to the turn and report it to the caller. Every message the
 * loop appends goes through here, because the caller cannot find them in
 * `messages` afterwards: the pre-send fit drops old turns from the front of
 * that same array, so its pre-turn length no longer marks where the turn began.
 */
export function appendMessage(ctx: LoopContext, message: ChatMessage): void {
	ctx.messages.push(message);
	ctx.options.onMessageAdded?.(message);
}

/**
 * Per-turn output ceiling, resolved for EVERY caller of the agent loop —
 * chat, shell and jobs alike — because this is the one place all three pass
 * through. Resolving it in `runEphemeralTurn` instead would have covered
 * jobs only, leaving the chat tab (which calls `runAgentLoop` directly, and
 * can itself be a file-writing turn) pinned to the fallback constant.
 *
 * An explicit per-call value always wins: shell code mode pins its own.
 */
function resolveMaxResponseTokens(options: AgentLoopOptions, expectsFileOutput: boolean): number {
	const settings = getSettings();
	const fromSettings =
		(expectsFileOutput ? settings.maxResponseTokensFileWrite : settings.maxResponseTokens) ??
		AGENT_LOOP_MAX_TOKENS;
	const requested =
		options.maxResponseTokens ??
		(options.scaleResponseToContext
			? Math.max(fromSettings, contextResponseFloor(options.contextSize ?? 0))
			: fromSettings);
	return clampToContext(requested, options.contextSize ?? 0);
}

/** The most a large window lets a response grow to on its own. */
const RESPONSE_FLOOR_MAX = 32_768;

/**
 * A response cap proportionate to the context window: an eighth of it, up to
 * RESPONSE_FLOOR_MAX. 32K for a 256K window; 4K for 32K, below any setting.
 */
export function contextResponseFloor(contextSize: number): number {
	if (contextSize <= 0) return 0;
	return Math.min(RESPONSE_FLOOR_MAX, Math.floor(contextSize / 8));
}

/**
 * How much room a turn's model calls get for their response.
 *
 * The prompt fit used to reserve the whole ceiling on every call. A file-write
 * turn's ceiling is half the window, so a Code turn on a 64K window had 32K
 * for its prompt, about 22K once the system prompt was in: two source files at
 * a time. The model summarised files it no longer had and made the rest up
 * (#1022). Now the fit reserves `promptReserve`, and each call is sent
 * whatever room the prompt leaves, up to the ceiling.
 */
export interface ResponseRoom {
	/** The `max_tokens` the last call was sent. */
	limit: number;
	/**
	 * Reserve the whole ceiling on the next call: the last one ran out of
	 * room, so the fit makes space for a full-length response.
	 */
	fullReserve: boolean;
}

/** The least the prompt fit leaves for a response. */
const RESPONSE_RESERVE_MIN = 8192;

/**
 * What the prompt fit reserves for the response: an eighth of the window, at
 * least RESPONSE_RESERVE_MIN, never more than the ceiling — or the ceiling
 * itself right after a call ran out of room.
 */
export function promptReserve(ctx: LoopContext): number {
	if (ctx.responseRoom.fullReserve) return ctx.maxResponseTokens;
	const reserve = Math.max(RESPONSE_RESERVE_MIN, contextResponseFloor(ctx.contextSize));
	return Math.min(ctx.maxResponseTokens, reserve);
}

/**
 * A ceiling can also be a RESERVATION: after a call runs out of room the next
 * fit reserves the whole ceiling (`promptReserve`), computing the prompt budget
 * as `contextSize - reserveOutput`. So a ceiling at or above the context window
 * would leave no room for the prompt and collapse the budget to 1 token,
 * trimming the conversation to nothing.
 *
 * That was reachable with the old 8K context tier (since removed) against the
 * default 8192 ceiling: exactly `8192 - 8192`. Imported or remote models can
 * still report windows that small. Capping output at
 * half the window keeps a usable prompt budget at every tier, and only binds
 * on the small ones — a 256K context clamps to 128K, far above any ceiling the
 * settings allow.
 */
function clampToContext(requested: number, contextSize: number): number {
	if (contextSize <= 0) return requested;
	return Math.min(requested, Math.floor(contextSize / 2));
}

/**
 * Build the per-turn LoopContext from the public `AgentLoopOptions`.
 * Applies defaults for optional fields and asks the tool registry for
 * the schema list filtered by working-dir presence, deep-research
 * mode, and vision support.
 */
export function buildLoopContext(options: AgentLoopOptions): LoopContext {
	const workingDir = options.workingDir ?? null;
	const shellMode = options.shellMode ?? false;
	const codeMode = options.codeMode ?? false;
	const codeAutoApprove = options.codeAutoApprove ?? false;
	const expectsFileOutput = options.expectsFileOutput ?? false;
	const maxResponseTokens = resolveMaxResponseTokens(options, expectsFileOutput);
	const descriptor = resolveBackendDescriptor(options.backend);
	const { tools, deferredTools } = options.turnTools ?? resolveTurnTools(options);
	const ctx: LoopContext = {
		messages: options.messages,
		tools,
		deferredTools,
		signal: options.signal,
		slot: options.slot,
		workingDir,
		contextSize: options.contextSize ?? 0,
		deepResearch: options.deepResearch ?? false,
		shellMode,
		codeMode,
		codeAutoApprove,
		interactive: options.interactive ?? false,
		conversationId: options.conversationId,
		notebookChat: options.notebookChat,
		askUser: options.askUser,
		skills: options.skills && {
			names: options.skills.catalog.map((s) => s.name),
			readable: readableSkills(options.skills, options.messages),
			projectRoot: options.skills.projectRoot,
			loaded: loadedSkillNames(options.messages),
			covers: coveredTools(options.skills.catalog)
		},
		writeRoot: options.writeRoot ?? null,
		writablePaths: options.writablePaths,
		thinkingEnabled: options.thinkingEnabled ?? null,
		reasoningEffort: options.reasoningEffort ?? null,
		samplingSource: options.samplingSource ?? 'profile',
		samplingParams: options.samplingParams ?? null,
		maxResponseTokens,
		responseRoom: { limit: maxResponseTokens, fullReserve: false },
		recallArchive: archiveFor(tools),
		shellCwd: options.shellCwd ?? null,
		shellSessionId: options.shellSessionId ?? null,
		codeSessionId: options.codeSessionId,
		jobRunId: options.jobRunId,
		shellSandbox: options.shellSandbox,
		requester: options.requester,
		codeReadOnly: options.codeReadOnly ?? false,
		codeRemote: options.codeRemote ?? false,
		codeWriteGuard: options.codeWriteGuard,
		codeEffort: options.codeEffort ?? null,
		codeMcpServers: options.codeMcpServers ?? null,
		toolAllowlist: options.toolAllowlist ? new Set(options.toolAllowlist) : undefined,
		subtask: options.subtask,
		subtasksStartedThisTurn: { count: 0 },
		feedbackThisTurn: { count: 0 },
		wslDistro: options.wslDistro ?? null,
		expectsFileOutput,
		pendingImages: [],
		userImages: latestUserImages(options.messages),
		userAudio: latestUserAudio(options.messages),
		filesWrittenThisTurn: new Set(),
		filesRewritableThisTurn: new Set(),
		maxIterations: options.maxIterations === undefined ? 8 : options.maxIterations,
		forceFinalTool: options.forceFinalTool ?? null,
		backend: options.backend ?? null,
		descriptor,
		options
	};
	preloadDocuments(ctx);
	return ctx;
}

/**
 * A request for a document file starts with the documents family loaded, as
 * if the model had called load_tools: the file-output hint on the message
 * names those tools.
 */
function preloadDocuments(ctx: LoopContext): void {
	const documents = ctx.deferredTools?.find((f) => f.id === 'documents');
	if (!ctx.expectsFileOutput || !documents || loadedFamilies(ctx.messages).has('documents')) {
		return;
	}
	const id = 'preload_documents';
	appendMessage(ctx, {
		role: 'assistant',
		content: '',
		tool_calls: [
			{
				id,
				type: 'function',
				function: { name: LOAD_TOOLS, arguments: JSON.stringify({ family: 'documents' }) }
			}
		]
	});
	appendMessage(ctx, { role: 'tool', tool_call_id: id, content: familyResult(documents) });
}
