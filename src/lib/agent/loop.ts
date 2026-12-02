/**
 * Agent loop driver. Iterates up to `maxIterations` times, dispatching
 * to `runIteration` each pass. Three terminal outcomes:
 *
 *   - 'complete'  the iteration already streamed the final answer →
 *                 just return from runAgentLoop.
 *   - 'break'     model output degraded mid-loop → fall out to the
 *                 max-iterations final-synthesis branch.
 *   - 'continue'  push messages and iterate again.
 *
 * All heavy lifting (HTTP, tool dispatch, nudges, streaming) lives in
 * `loop/iteration.ts`; the per-turn nudge counters live in
 * `loop/nudges.ts`.
 */

import type { CommandSandbox } from '#lib/ipc/gen/CommandSandbox.ts';
import type { FeedbackTurn } from '#lib/harnessFeedback/report.ts';
import type { SubtaskState, SubtaskStops } from '#lib/code/subtask.ts';
import type { TurnSkills } from '#lib/skills/turn.ts';
import type { BackendOverride, StreamChunk, Usage } from '#lib/api.ts';
import type { PartialToolCall } from '#lib/streamAssembly.ts';
import type { ResolvedToolCall } from '#lib/agent/parser.ts';
import type { Artifact, LintIssue, ToolContext } from '#lib/agent/tools/index.ts';
import type { CodeWriteGuard } from '#lib/agent/tools/types.ts';
import type { HeldSlot } from '#lib/agent/inferenceQueue.svelte.ts';
import type { ContextManagedInfo } from '#lib/agent/contextBudget.ts';
import type { FileDiff } from '#lib/code/diff.ts';
import type { SessionHelperConfig } from '#lib/code/db.ts';
import type { SamplingParams } from '#lib/stores/settings.ts';
import { isVerbosePayloads, logDebug } from '#lib/debugLog.ts';
import { isAbortError } from '#lib/utils/error.ts';
import { NudgeState } from '#lib/agent/loop/nudges.ts';
import { queuedSteering, type SteeringMessage } from '#lib/agent/loop/steeringQueue.ts';
import {
	handleStepLimitCheckpoint,
	handleStuckCheckpoint,
	UNLIMITED_MAX_FREE_RETRIES,
	type BudgetState,
	type CheckpointDecision,
	type CheckpointEvent
} from '#lib/agent/loop/checkpoint.ts';
import {
	buildLoopContext,
	LoopState,
	runIteration,
	runMaxIterationsFinalSynthesis,
	type LoopContext
} from '#lib/agent/loop/iteration.ts';

export { isCodeContext } from '#lib/agent/loop/iteration.ts';
export type { SteeringMessage } from '#lib/agent/loop/steeringQueue.ts';
export type { CheckpointDecision, CheckpointEvent } from '#lib/agent/loop/checkpoint.ts';
export type { StuckReason } from '#lib/agent/loop/stuckness.ts';
export type { PartialToolCall } from '#lib/streamAssembly.ts';

/** How `onStreamChunk` labels a chunk. */
export interface StreamChunkMeta {
	/** From a tool round still in flight: show it, but it is not the answer. */
	provisional: true;
}

/**
 * Why a turn ended.
 *  - 'complete'        the model finished its answer on its own (normal).
 *  - 'max_iterations'  the loop used up its whole iteration budget and was
 *                      forced to wrap up — what users perceive as the agent
 *                      "giving up" but is really the turn-count cap.
 *  - 'forced_stop'     the loop broke early because output degraded (a bare
 *                      URL, a naked tool call, or the same command repeated).
 *  - 'capped'          `stopBeforeRound` ended it before a model call: a
 *                      caller's own cap (a subtask profile's rounds or
 *                      spend). No wrap-up call is made; the caller makes its own.
 * Only the latter three are surfaced as a "stopped" indicator in the chat log.
 */
export type AgentStopReason = 'complete' | 'max_iterations' | 'forced_stop' | 'capped';

/**
 * Timing and token accounting for one model call, split into the reasoning
 * and answer channels.
 *
 * Character counts are exact — every path converges on `<think>`-tagged text
 * (see `splitThinkChannels`), so the boundary is known precisely. Tokens and
 * milliseconds are NOT: the servers we talk to report one `completion_tokens`
 * and one duration for the whole call, with no per-channel breakdown. Both are
 * therefore apportioned by the character ratio, which holds up because
 * generation rate is near-constant within a call. Consumers must present these
 * as estimates.
 */
export interface CallStats {
	durationMs: number;
	completionTokens: number;
	/** Prompt tokens this call sent. Summed across a step it is tokens
	 *  *processed* — every call re-sends its prompt — not context size. */
	promptTokens: number;
	/** Exact. */
	reasoningChars: number;
	/** Exact. */
	answerChars: number;
	/** Exact when the backend reported the split, else apportioned by
	 *  character ratio. `reasoningExact` says which, so the UI can mark an
	 *  estimate as one instead of presenting arithmetic on a proxy as fact. */
	reasoningTokens: number;
	/** True when `reasoningTokens` came from the backend rather than the
	 *  character-ratio estimate. */
	reasoningExact: boolean;
	/** Apportioned by character ratio — an estimate. No backend reports a
	 *  per-channel duration, so this one is always an estimate. */
	reasoningMs: number;
}

/** Metadata passed to `onComplete` so callers can tell natural completion
 *  apart from a system-forced stop and label the turn accordingly. */
export interface CompletionMeta {
	stopReason: AgentStopReason;
	/**
	 * Steering (see `AgentLoopOptions.takeSteering`) still queued when the
	 * turn ended, which the model never saw. Present only when non-empty, so
	 * the caller can put it back in the input box rather than lose it.
	 */
	undeliveredSteering?: SteeringMessage[];
	/**
	 * The turn was cancelled. Set only on the `onComplete` an aborted loop
	 * makes to hand back `undeliveredSteering`; the loop still throws its
	 * AbortError afterwards.
	 */
	aborted?: boolean;
}

export interface SearchStep {
	id: string;
	toolName: string;
	query: string;
	status: 'running' | 'done';
	result?: string;
	/**
	 * Optional data URL for an inline thumbnail to render under this step
	 * in the chat UI. Populated by tools that produce viewable images —
	 * currently fs_read_image (for images loaded from the workdir) and
	 * fs_download_url when the downloaded file has an image extension.
	 */
	thumbDataUrl?: string;
	/**
	 * The same picture in the image cache, by hash, in place of
	 * `thumbDataUrl`: the Code tab keeps its steps' pictures there
	 * (`#lib/code/stepImages.ts`) so a long session's thread stays small.
	 */
	thumbHash?: string;
	/**
	 * Multi-artifact channel — currently used by the Python sandbox to
	 * surface plots (image artifacts) and DataFrame tables (HTML artifacts)
	 * inline beneath the tool step. Renderable but not echoed to the model.
	 */
	artifacts?: Artifact[];
	/**
	 * Full tool-call arguments. Stashed at onToolStart so renderers can
	 * present richer detail than the one-line `query` label — currently
	 * used by SearchStep to show a syntax-highlighted code block under
	 * each run_python step.
	 */
	args?: Record<string, unknown>;
	/**
	 * Lint diagnostics from the pre-run ruff pass that short-circuited a
	 * run_python call. When present, the UI renders a compact "lint
	 * failed: <code> <message>" strip instead of the full code + result
	 * block. The model still sees the formatted error string in `result`.
	 */
	lintIssues?: LintIssue[];
	/**
	 * Transient status shown on a running step while it works — currently
	 * run_python reporting "Installing plotly…" during a first-import
	 * package download. Set via the loop's onToolProgress callback and
	 * dropped when the step transitions to 'done'.
	 */
	installStatus?: string;
	/**
	 * The hero image a fetched page declared about itself. Set only by
	 * `fetch_url` / `research_url`.
	 *
	 * Recorded on the step rather than only shown to the model because the
	 * step list is what the image resolver reads to decide which URLs a
	 * conversation is allowed to fetch. See `images/eligible`.
	 */
	heroImage?: string;
	/** The line diff a Code-tab write attached (`ToolExecOutput.fileDiff`). */
	fileDiff?: FileDiff;
	/**
	 * The model's reasoning before it made this call, on the first step of a
	 * batch. Set by the Code tab, which shows it above the step.
	 */
	reasoning?: string;
	/**
	 * The text the model wrote alongside this call's batch, on its first step.
	 * Set by the Code tab, which shows it between the reasoning and the step.
	 * The thread keeps it too, on the message carrying the calls.
	 */
	lead?: string;
	/** A `delegate` call's subtask: its status, its own steps and its report. */
	subtask?: SubtaskState;
}

export interface AgentLoopOptions {
	messages: import('#lib/api.ts').ChatMessage[];
	/**
	 * The turn's tools, when the caller decided them to build its prompt
	 * (`resolveTurnTools`). Otherwise the loop decides them from these options.
	 */
	turnTools?: import('#lib/agent/loop/turnTools.ts').TurnTools;
	workingDir?: string | null;
	onToolStart: (call: ResolvedToolCall) => void;
	/**
	 * Shell tab's current working directory, threaded to the tool context
	 * so shell-mode fs_* tools can resolve relative paths against it.
	 */
	shellCwd?: string | null;
	/**
	 * Active Shell PTY session id, threaded to the tool context so the
	 * Code-mode run_command tool can drive the live terminal.
	 */
	shellSessionId?: number | null;
	/** The Code session running this turn; see ToolContext.codeSessionId. */
	codeSessionId?: string;
	/** The job run this turn belongs to; see ToolContext.jobRunId. */
	jobRunId?: number;
	/** The sandbox for this turn's commands; see ToolContext.shellSandbox. */
	shellSandbox?: CommandSandbox;
	/** Who is asking in an approval prompt; see ToolContext.requester. */
	requester?: () => string;
	/** A read-only Code session; see ToolContext.codeReadOnly. */
	codeReadOnly?: boolean;
	/** A Code turn started from another computer; see ToolContext.codeRemote. */
	codeRemote?: boolean;
	/** The Code session's WSL distro; see ToolContext.wslDistro. */
	wslDistro?: string | null;
	/** One writer per folder; see ToolContext.codeWriteGuard. */
	codeWriteGuard?: CodeWriteGuard;
	/** The session's effort, for the subtasks it starts; see ToolContext.codeEffort. */
	codeEffort?: string | null;
	/** The Code session's helpers; see ToolSchemaOpts.codeHelpers. */
	codeHelpers?: string[] | null;
	/** The Code session's own helper settings; see ToolSchemaOpts.codeHelperConfig. */
	codeHelperConfig?: SessionHelperConfig | null;
	/** The Code session's MCP server allowlist; see ToolSchemaOpts.codeMcpServers. */
	codeMcpServers?: string[] | null;
	/** The turn is a subtask's; see ToolContext.subtask. */
	subtask?: { depth: 1 };
	/** Helpers whose tools the subtask may have; see ToolSchemaOpts.subtaskHelpers. */
	subtaskHelpers?: string[];
	/** A `delegate` call's subtask changed: its card's state, for `call`'s step. */
	onSubtaskUpdate?: (call: ResolvedToolCall, state: SubtaskState) => void;
	/** See ToolContext.onSubtaskUsage. */
	onSubtaskUsage?: (usage: Usage, ownModel?: boolean) => void;
	/** Stop handles for the turn's subtasks; see ToolContext.subtaskStops. */
	subtaskStops?: SubtaskStops;
	/** See ToolContext.startBackgroundSubtask. */
	startBackgroundSubtask?: ToolContext['startBackgroundSubtask'];
	/** A job's turn; see ToolContext.jobSubtasks. */
	jobSubtasks?: ToolContext['jobSubtasks'];
	/** A command is waiting for the user's approval; see ToolContext.onApprovalWait. */
	onApprovalWait?: (waiting: boolean) => void;
	/**
	 * Optional progress channel for a running tool call. Wired to the
	 * tool's ToolContext.onProgress so a long-running tool can update its
	 * card mid-flight (e.g. run_python surfacing a package install).
	 */
	onToolProgress?: (call: ResolvedToolCall, status: string) => void;
	onToolEnd: (
		call: ResolvedToolCall,
		result: string,
		thumbDataUrl?: string,
		artifacts?: Artifact[],
		lintIssues?: LintIssue[],
		heroImage?: string,
		fileDiff?: FileDiff
	) => void;
	/**
	 * Answer text as it is produced. With `streamToolRounds`, a tool round's
	 * reasoning and text arrive here too, marked `meta.provisional`: they are
	 * for display only, since the round may yet end in tool calls or a nudge.
	 * Whatever of it becomes the answer is sent again, unmarked, exactly as
	 * without the option — so a caller that builds its answer from this
	 * callback must skip provisional chunks.
	 */
	onStreamChunk: (chunk: StreamChunk, meta?: StreamChunkMeta) => void;
	/**
	 * Stream every model call that offers tools instead of waiting for the
	 * whole response, so a UI can show the round as it is written. The
	 * assembled response is the one a non-streaming call returns, and
	 * everything after the call runs unchanged. Off by default.
	 */
	streamToolRounds?: boolean;
	/**
	 * A streamed tool round is about to be sent (`streamToolRounds`). Anything
	 * provisional from an earlier round is stale from here: that round has
	 * ended, or is being retried.
	 */
	onToolRoundStart?: () => void;
	/**
	 * Fired when an automatic post-response check rejects a draft and starts a
	 * follow-up round (e.g. searching for real images or additional sources),
	 * carrying a short human-readable label so streaming UIs can explain why
	 * the provisional text reset.
	 */
	onNudge?: (reason: string) => void;
	/**
	 * A tool call in a streamed tool round, each time the stream adds to it.
	 * `index` is the call's position in the round.
	 */
	onToolCallDelta?: (index: number, call: PartialToolCall) => void;
	/** Called once the turn settles. `meta.stopReason` distinguishes a natural
	 *  finish from a system-forced stop (turn-limit / degraded output). */
	onComplete: (meta?: CompletionMeta) => void;
	onError: (error: Error) => void;
	onUsageUpdate?: (usage: Usage) => void;
	/**
	 * Called when the pre-send context guard had to reduce the prompt
	 * (trim tool results, truncate, or drop old turns) to fit the model's
	 * context window. Lets the UI surface a notice that history was
	 * compacted. Not called when the prompt already fit.
	 */
	onContextManaged?: (info: ContextManagedInfo) => void;
	/**
	 * Each message the loop appends to `messages`, as it is appended and before
	 * any trim stubs it. The way to know what a turn added: slicing `messages`
	 * from its pre-turn length skips as many messages as the context fit dropped.
	 */
	onMessageAdded?: (message: import('#lib/api.ts').ChatMessage) => void;
	/**
	 * Wall-clock duration + completion-token count of each model call this
	 * turn made. Used to compute a tok/s indicator for the assistant
	 * message. The last invocation before onComplete corresponds to the
	 * call whose content was committed.
	 */
	onCallStats?: (stats: CallStats) => void;
	/**
	 * Reasoning text from a model call, as soon as that call returns.
	 *
	 * Separate from `onStreamChunk` because most turns never stream: a turn
	 * with `forceFinalTool` — which is every autonomous-coding turn — is
	 * answered by a non-streaming call and returns without ever reaching the
	 * final-synthesis stream. Its reasoning arrives in one piece at the end of
	 * the call, and this is the only way a UI can see it.
	 */
	onReasoning?: (reasoning: string) => void;
	signal?: AbortSignal;
	/**
	 * The turn's inference slot. The loop gives it back while long tools run;
	 * omitted, it never does.
	 */
	slot?: HeldSlot;
	/**
	 * Max productive iterations before pausing/wrapping up. `undefined`
	 * defaults to 8; explicit `null` means unlimited.
	 */
	maxIterations?: number | null;
	/**
	 * Interactive mid-turn checkpoint handler. When provided, hitting a step
	 * limit or stuckness threshold pauses the loop (releasing `slot` while
	 * waiting) and lets the user continue, lift the cap, steer, or wrap up.
	 * Omitted on non-interactive/remote turns, which fall back to hard wrap-up.
	 */
	onCheckpoint?: (event: CheckpointEvent) => Promise<CheckpointDecision>;
	/**
	 * Configured server context size. Used for in-loop trimming of older
	 * tool results when a single research turn would otherwise blow context.
	 */
	contextSize?: number;
	/**
	 * When true, the loop runs in deep-research mode: fetch_url is removed
	 * from the tool list so the model must use research_url for every page.
	 */
	deepResearch?: boolean;
	/**
	 * When true, the current user turn asked for a file output (PDF, docx,
	 * etc.) and a working directory is set. Enables a safety check: if the
	 * turn is about to end without any fs_write_* tool having been called,
	 * and the model's final response claims it wrote a file, we nudge the
	 * model to actually call the write tool. Small local models sometimes
	 * emit a plausible-sounding "I wrote the PDF to /path/foo.pdf" message
	 * with no underlying tool call — this flag lets us catch that.
	 */
	expectsFileOutput?: boolean;
	/**
	 * Whether the active backend's model supports vision (image input).
	 * Defaults to true to preserve existing behavior for the local Qwen
	 * 3.5 setup. When false, vision-dependent filesystem tools
	 * (fs_read_image, fs_read_pdf_pages) are filtered out of the tool
	 * list so the model never attempts to load an image in the first
	 * place. Probed at configure-time for remote backends.
	 */
	visionSupported?: boolean;
	/**
	 * When true, the loop is being driven by the Shell tab. fs_read_*
	 * tools dispatch to absolute-path Rust commands and the workingDir
	 * requirement is waived (the Shell tab does not have a workdir).
	 * Defaults to false.
	 */
	shellMode?: boolean;
	/**
	 * When true, the loop is being driven by the Code tab: the lean code
	 * toolset (read/write/edit/grep/glob + run_command + web research) is
	 * exposed and fs/exec tools resolve against the mandatory working
	 * directory. Defaults to false.
	 */
	codeMode?: boolean;
	/**
	 * True when a live user is present to answer interactive tools
	 * (ask_user_question). Set by chat and by foreground guided-planning runs.
	 * Defaults to false so background/scheduled jobs don't hang on a question
	 * with no one to answer (the tool fails safe instead).
	 */
	interactive?: boolean;
	/** The chat conversation, for tools that keep what they make with it. */
	conversationId?: string;
	/**
	 * Deferred families this turn sends whole, as if already loaded: a
	 * notebook's own chat keeps `notebooks` (see `splitTurnTools`).
	 */
	keepFamilies?: readonly string[];
	/** The notebook a notebook's own chat works in; see `ToolContext.notebookChat`. */
	notebookChat?: { notebookId: string; title: string };
	/**
	 * Where `ask_user_question` sends its question when the person who can
	 * answer is not at this keyboard — a remote chat guest, say. See
	 * `ToolContext.askUser`.
	 */
	askUser?: ToolContext['askUser'];
	/**
	 * Skills the model may load this turn. Set only by Chat and Shell (see
	 * `#lib/skills/turn.ts`); without it the skills tools are not offered.
	 */
	skills?: TurnSkills;
	/**
	 * When set, file writes are confined to this directory (relative to the
	 * working dir). fs_write_text rejects writes outside it. Used by
	 * guided-planning runs to keep the agent inside its plan output folder.
	 */
	writeRoot?: string | null;
	/** The only files this turn may write; see ToolContext.writablePaths. */
	writablePaths?: string[];
	/**
	 * Companion flag to codeMode: when true, `run_command` runs risky
	 * commands without prompting. Defaults to false (the user opts in via
	 * Settings → Code).
	 */
	codeAutoApprove?: boolean;
	/**
	 * Per-turn reasoning override. `undefined`/`null` uses the global
	 * `thinkingEnabled` setting; `true`/`false` forces reasoning on/off for
	 * this turn (the Code tab's per-tab toggle).
	 */
	thinkingEnabled?: boolean | null;
	/**
	 * Per-turn reasoning effort — how hard to think, for models that expose
	 * that as a separate axis from on/off. `undefined`/`null` uses the global
	 * `reasoningEffort` setting. Validated against the model's advertised
	 * levels at send time, so a level this backend's model doesn't know is
	 * dropped rather than sent.
	 */
	reasoningEffort?: string | null;
	/**
	 * Where this turn's sampling values come from. Omitted = 'profile', the
	 * historical behavior (discovered presets over the built-in family
	 * profile). 'server' sends no sampling fields at all, so a server whose
	 * operator configured its own values keeps them; 'custom' sends
	 * `samplingParams` verbatim. Set per job — see
	 * `#lib/agent/jobs/modelAdvanced`.
	 */
	samplingSource?: 'server' | 'profile' | 'custom';
	/** Values for `samplingSource: 'custom'`; ignored otherwise. */
	samplingParams?: SamplingParams | null;
	/**
	 * Override the per-call response token budget (`max_tokens`). Defaults to
	 * the agent-loop default. Reasoning models that "think" extensively need a
	 * bigger budget or they get truncated mid-thought before emitting a tool
	 * call — the Code tab raises this when reasoning is on.
	 */
	maxResponseTokens?: number;
	/**
	 * Let a large context window raise the response cap above the setting:
	 * the larger of the setting and contextResponseFloor(contextSize). Job
	 * turns set it — the setting's default suits small local models, and a job
	 * on a 256K-window model had its report cut off at 8K. Ignored when
	 * `maxResponseTokens` is pinned.
	 */
	scaleResponseToContext?: boolean;
	/**
	 * When set, the turn exposes EXACTLY these tools (by name), bypassing the
	 * mode-based tool filters. Used by audit runs to pin a turn to a precise
	 * read-only subset plus a structured-output tool. See `getToolSchemas`.
	 */
	toolAllowlist?: Iterable<string>;
	/**
	 * How this turn's `haruspex_feedback` reports are labelled. On an
	 * allowlisted turn it is also what offers the tool: a job's turns set it,
	 * a remote guest's and memory's bookkeeping turns do not.
	 */
	feedback?: FeedbackTurn;
	/**
	 * When set, the turn MUST end with a call to this tool. If the model
	 * reaches the iteration cap (or tries to answer in prose) without having
	 * called it, the loop forces one final `tool_choice`-pinned call so the
	 * tool's arguments are captured deterministically. Used by audit runs,
	 * where a free-text answer is useless — only the submit_findings /
	 * submit_verdict call carries the result. No-op for normal turns.
	 */
	forceFinalTool?: string;
	/**
	 * Asked after each tool batch, with that batch's calls: true ends the turn
	 * there, with no further model call. For a stage whose "done" is decided
	 * in code, so a model that has already passed can't keep polishing to its
	 * iteration cap.
	 */
	endTurnWhen?: (calls: ResolvedToolCall[]) => boolean | Promise<boolean>;
	/**
	 * Asked before each model call after the first: true ends the turn there,
	 * with stop reason 'capped' and no further call, not even a wrap-up. For a
	 * caller with a cap of its own (a subtask profile's rounds or spend) that
	 * asks for the report itself.
	 */
	stopBeforeRound?: () => boolean;
	/**
	 * Remote backend override applied to every model call in this turn. When
	 * set, requests route to this server/model instead of the global Settings
	 * backend — the mechanism behind per-job model selection. Absent → Settings.
	 */
	backend?: BackendOverride;
	/**
	 * Steering: messages the user typed while the turn was running. Drained at
	 * the iteration boundary — after a tool batch's results are appended,
	 * before the next model call — and appended as `user` messages. Never
	 * drained mid-stream or mid-tool. If the model finishes while texts are
	 * still queued, the loop runs one more iteration instead of completing.
	 * Whatever is still queued when the turn ends (or is aborted) comes back
	 * in `onComplete`'s `meta.undeliveredSteering`. Returns and clears the
	 * queue; an empty array means nothing is waiting.
	 */
	takeSteering?: () => SteeringMessage[];
	/** Fired with the messages each time steering is delivered to the model. */
	onSteering?: (steers: SteeringMessage[]) => void;
}

/**
 * Wrap `onComplete` so a turn that ends with steering still queued hands it
 * back in `meta.undeliveredSteering`. Identity when the caller doesn't steer.
 */
function withSteeringHandback(options: AgentLoopOptions): AgentLoopOptions {
	const take = options.takeSteering;
	if (!take) return options;
	return {
		...options,
		onComplete: (meta) => {
			const left = queuedSteering(take);
			options.onComplete(
				left.length > 0 ? { stopReason: 'complete', ...meta, undeliveredSteering: left } : meta
			);
		}
	};
}

export async function runAgentLoop(options: AgentLoopOptions): Promise<void> {
	try {
		await runLoop(withSteeringHandback(options));
	} catch (e) {
		// Cancelled with steering still queued: give it back before the abort
		// propagates, so the UI can restore it to the input box.
		if (isAbortError(e) && options.takeSteering) {
			const left = queuedSteering(options.takeSteering);
			if (left.length > 0) {
				options.onComplete({ stopReason: 'complete', aborted: true, undeliveredSteering: left });
			}
		}
		throw e;
	}
}

function chargeContinueStep(
	state: LoopState,
	budgets: BudgetState,
	freeRetries: number,
	iteration: number
): number {
	const maxFreeRetries = budgets.budget ?? UNLIMITED_MAX_FREE_RETRIES;
	if (state.allWebReadsBlocked && freeRetries < maxFreeRetries) {
		const next = freeRetries + 1;
		logDebug('agent', 'free retry: turn spent only on blocked web reads', {
			iteration,
			freeRetries: next,
			maxFreeRetries
		});
		return next;
	}
	if (state.steeringContinue) {
		logDebug('agent', 'steering: extra iteration for queued input', { iteration });
		return freeRetries;
	}
	budgets.consumed++;
	return freeRetries;
}

/**
 * Check if `budgets` reached its cap before the next round. Returns:
 *  - `null` to keep looping, or
 *  - the terminal `stopReason` to exit to final synthesis.
 */
async function checkStepBudget(
	ctx: LoopContext,
	budgets: BudgetState,
	iteration: number
): Promise<'max_iterations' | 'complete' | null> {
	if (budgets.budget === null || budgets.consumed < budgets.budget) return null;
	if (!ctx.options.onCheckpoint) return 'max_iterations';
	return (await handleStepLimitCheckpoint(ctx, budgets, iteration)) === 'wrap_up'
		? 'complete'
		: null;
}

/**
 * Handle an iteration `'break'` outcome. Returns:
 *  - `null` to resume the loop (user chose Continue/Unlimited on stuckness), or
 *  - the terminal `stopReason` to exit to final synthesis.
 */
async function checkBreakOutcome(
	ctx: LoopContext,
	state: LoopState,
	budgets: BudgetState,
	iteration: number
): Promise<'forced_stop' | 'complete' | null> {
	if (!state.stuckEvent || !ctx.options.onCheckpoint) return 'forced_stop';
	return (await handleStuckCheckpoint(ctx, state, budgets, iteration)) === 'wrap_up'
		? 'complete'
		: null;
}

async function runLoop(options: AgentLoopOptions): Promise<void> {
	const ctx = buildLoopContext(options);
	const state = new LoopState();
	const nudges = new NudgeState();

	logDebug('agent', 'runAgentLoop start', {
		maxIterations: ctx.maxIterations,
		workingDir: ctx.workingDir,
		contextSize: ctx.contextSize,
		deepResearch: ctx.deepResearch,
		expectsFileOutput: ctx.expectsFileOutput,
		visionSupported: options.visionSupported ?? true,
		toolNames: ctx.tools.map((t) => t.function.name),
		messageCount: ctx.messages.length,
		...(isVerbosePayloads() ? { messages: ctx.messages } : {})
	});

	const budgets: BudgetState = {
		budget: ctx.maxIterations,
		initialBudget: ctx.maxIterations,
		consumed: 0
	};
	let stopReason: 'max_iterations' | 'forced_stop' | 'complete';
	let freeRetries = 0;
	let iteration = 0;
	for (;;) {
		if (ctx.signal?.aborted) throw new DOMException('Aborted', 'AbortError');
		if (iteration > 0 && options.stopBeforeRound?.()) {
			logDebug('agent', 'branch=capped stop', { iteration });
			options.onComplete({ stopReason: 'capped' });
			return;
		}
		const budgetStop = await checkStepBudget(ctx, budgets, iteration);
		if (budgetStop) {
			stopReason = budgetStop;
			break;
		}
		iteration++;
		const outcome = await runIteration(ctx, state, nudges, iteration);
		if (outcome === 'complete') return;
		if (outcome === 'break') {
			const breakStop = await checkBreakOutcome(ctx, state, budgets, iteration);
			if (breakStop) {
				stopReason = breakStop;
				break;
			}
			continue;
		}
		freeRetries = chargeContinueStep(state, budgets, freeRetries, iteration);
	}

	await runMaxIterationsFinalSynthesis(ctx, state, nudges, stopReason);
}
