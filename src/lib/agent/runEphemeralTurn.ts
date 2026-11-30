/**
 * One-shot agent turn that runs without touching the chat store.
 *
 * The chat path in `stores/chat.svelte.ts` is bound to a persisted
 * conversation row and a lot of UI-side bookkeeping (turn ids, citations,
 * partial-on-abort commit, etc.). Jobs need none of that — they just want
 * "given this prompt, drive the agent loop and hand back the final
 * assistant text". This helper is that entry point.
 *
 * The caller is responsible for:
 *   - Wrapping the call in `runWithAutoApprove` when the job opts in.
 *   - Threading an AbortSignal for cancellation.
 *   - Reading streaming text via the `onAssistantDelta` callback if it
 *     wants a live preview (the runner does, the UI reflects it).
 */

import { scratchPromptLines } from '#lib/agent/scratch.ts';
import { mergeLeadingSystemMessages } from '#lib/api.ts';
import type { CommandSandbox } from '#lib/ipc/gen/CommandSandbox.ts';
import type { BackendOverride, ChatMessage, Usage } from '#lib/api.ts';
import type { AgentLoopOptions, CallStats } from '#lib/agent/loop.ts';
import type { ContextManagedInfo } from '#lib/agent/contextBudget.ts';
import type { SamplingParams } from '#lib/stores/settings.ts';
import type { ResolvedToolCall } from '#lib/agent/parser.ts';
import type { Artifact, LintIssue, ToolContext } from '#lib/agent/tools/index.ts';
import { runTurnCore } from '#lib/agent/runTurn.ts';
import {
	buildSystemPrompt,
	looksLikeFileOutputRequest,
	offeredToolNames
} from '#lib/agent/systemPrompt.ts';
import { resolveTurnTools, type TurnTools } from '#lib/agent/loop/turnTools.ts';
import { finalizeStreamText } from '#lib/markdown.ts';
import { formatTodayLong } from '#lib/utils/format.ts';

export interface EphemeralTurnOptions {
	userMessage: string;
	/**
	 * Earlier turns in this conversation, oldest first, placed between the
	 * system prompt and `userMessage`. Omit for a genuinely one-shot turn —
	 * which is what every job does, and what this helper originally assumed.
	 * Remote chat sessions are the exception: they are real conversations, and
	 * the caller owns trimming them to fit (see `lib/remote/conversation.ts`).
	 */
	history?: ChatMessage[];
	workingDir: string | null;
	contextSize: number;
	maxIterations?: number | null;
	deepResearch?: boolean;
	visionSupported?: boolean;
	/** Pin the turn to an exact tool subset (by name). See `getToolSchemas`. */
	toolAllowlist?: Iterable<string>;
	/** How `haruspex_feedback` reports are labelled. See `AgentLoopOptions`. */
	feedback?: AgentLoopOptions['feedback'];
	/** Force the turn to end with a call to this tool. See `AgentLoopOptions`. */
	forceFinalTool?: string;
	/** End the turn after a tool batch when this says so. See `AgentLoopOptions`. */
	endTurnWhen?: AgentLoopOptions['endTurnWhen'];
	/** Remote backend override for this turn's model calls. See `AgentLoopOptions`. */
	backend?: BackendOverride;
	/** The turn's inference slot, given back while long tools run. See `AgentLoopOptions`. */
	slot?: AgentLoopOptions['slot'];
	/**
	 * True when a live user can answer interactive tools (ask_user_question) —
	 * set by foreground guided-planning runs. Defaults to false so unattended
	 * jobs don't hang on a question with no one present.
	 */
	interactive?: boolean;
	/** The job run this turn belongs to; see ToolContext.jobRunId. */
	jobRunId?: number;
	/** The sandbox for this turn's commands; see ToolContext.shellSandbox. */
	shellSandbox?: CommandSandbox;
	/** The conversation the turn is saved in; see ToolContext.conversationId. */
	conversationId?: string;
	/** Deferred families sent whole; see AgentLoopOptions.keepFamilies. */
	keepFamilies?: readonly string[];
	/** A notebook's own chat; see ToolContext.notebookChat. */
	notebookChat?: { notebookId: string; title: string };
	/**
	 * Where `ask_user_question` sends its question when the person who can
	 * answer it is somewhere else — a remote chat guest. See
	 * `ToolContext.askUser`.
	 */
	askUser?: ToolContext['askUser'];
	/**
	 * Tell the default system prompt about `haruspex_docs`, for a turn whose
	 * allowlist offers it (a remote guest). Ignored with a `systemPrompt`.
	 */
	guidePrompt?: boolean;
	/** Confine writes to this dir (relative to workingDir). See AgentLoopOptions. */
	writeRoot?: string | null;
	/**
	 * Per-job reasoning override. `undefined`/`null` inherits the global
	 * `thinkingEnabled` setting — which was the only option jobs had before
	 * this existed, and meant an unattended run could not be told to stop
	 * reasoning without changing a global.
	 */
	thinkingEnabled?: boolean | null;
	/**
	 * Per-job reasoning effort. `undefined`/`null` inherits the global
	 * selection; either way it is validated against the model's advertised
	 * levels before anything is sent. See AgentLoopOptions.
	 */
	reasoningEffort?: string | null;
	/** Where sampling values come from. See AgentLoopOptions. */
	samplingSource?: 'server' | 'profile' | 'custom';
	/** Values for `samplingSource: 'custom'`; ignored otherwise. */
	samplingParams?: SamplingParams | null;
	/**
	 * Per-call output token ceiling. Omit to resolve it from Settings → Inference →
	 * Model defaults: the file-write cap when `expectsFileOutput` is set, the
	 * base cap otherwise. Set it only to pin a turn to an exact budget.
	 */
	maxResponseTokens?: number;
	/**
	 * Force the file-write hallucination guard on for this turn, regardless of
	 * the user message. The default heuristic sniffs the user message for binary
	 * document keywords (PDF/docx/…) — but a caller that KNOWS the turn must
	 * produce a file (e.g. a guided-planning write turn emitting markdown) can
	 * assert it directly instead of relying on that sniff. Omit to keep the
	 * heuristic (chat behavior unchanged).
	 */
	expectsFileOutput?: boolean;
	/**
	 * Replace the default system prompt with this exact text. Used by the
	 * guided-planning stages, which drive the turn with their own instructions
	 * rather than the chat/agent system prompt.
	 */
	systemPrompt?: string;
	signal?: AbortSignal;
	/**
	 * Prompt/completion token usage as each model call reports it. Jobs use
	 * this for a per-step context gauge; without it a job running against its
	 * own model had no token numbers anywhere in the UI.
	 */
	onUsageUpdate?: (usage: Usage) => void;
	/** Per-call timing and reasoning/answer split. See `CallStats`. */
	onCallStats?: (stats: CallStats) => void;
	/** Each time the loop trimmed or fitted the conversation to the window. */
	onContextManaged?: (info: ContextManagedInfo) => void;
	/**
	 * Reasoning text as each model call returns it. The only route for a
	 * forced-tool turn, which never streams.
	 */
	onReasoning?: (reasoning: string) => void;
	onAssistantDelta?: (full: string) => void;
	onToolStart?: (call: ResolvedToolCall) => void;
	/** A job's turn, whose `delegate` starts read-only subtasks; see ToolContext.jobSubtasks. */
	jobSubtasks?: ToolContext['jobSubtasks'];
	/** A `delegate` call's subtask changed; see AgentLoopOptions.onSubtaskUpdate. */
	onSubtaskUpdate?: AgentLoopOptions['onSubtaskUpdate'];
	/**
	 * Keep an answer cut off at the response cap rather than failing the turn;
	 * the result's `cutOff` says it happened. See TurnHooks.keepCutOffAnswer.
	 */
	keepCutOffAnswer?: boolean;
	/** See AgentLoopOptions.scaleResponseToContext. */
	scaleResponseToContext?: boolean;
	/** Mid-turn interactive step-limit / stuckness checkpoint. */
	onCheckpoint?: AgentLoopOptions['onCheckpoint'];
	/** Fired when checkpoint steering is delivered to the model. */
	onSteering?: AgentLoopOptions['onSteering'];
	onToolEnd?: (
		call: ResolvedToolCall,
		result: string,
		thumbDataUrl?: string,
		artifacts?: Artifact[],
		lintIssues?: LintIssue[]
	) => void;
}

export interface EphemeralTurnResult {
	/** Visible answer text: reasoning and tool-call artifacts stripped. */
	finalText: string;
	/** The unstripped buffer, `<think>` blocks intact, for UI that renders them. */
	rawText: string;
	/**
	 * Set when the answer stopped at the response cap and the caller asked to
	 * keep it (`keepCutOffAnswer`): why it stopped, in the user's terms.
	 */
	cutOff?: string;
}

/**
 * The ambient facts a turn needs that are true of the RUN rather than the task
 * — stated for a caller that brought its own system prompt.
 *
 * `buildSystemPrompt` provides these, but a custom `systemPrompt` REPLACES it
 * rather than adding to it, and every job pipeline passes its own. So guided
 * planning and autonomous coding ran without ever being told the date or their
 * working directory: a planning run tried `fs_list_dir /` and got "path
 * escapes working directory" back, and reasoned about "the current stable
 * release" of a crate with no idea what today is.
 *
 * Deliberately only what the runtime actually enforces or knows, so a
 * pipeline's own instructions stay authoritative and this cannot contradict
 * them. Chat-shaped sections of the full prompt — citation formatting, the
 * response-format preference, memories, images — are NOT reproduced here: they
 * are scoped to chat by design, and a job's prompt says how its own output
 * should look.
 */
export function ambientContextNote(opts: {
	workingDir: string | null;
	writeRoot?: string | null;
}): string {
	const lines: string[] = [
		'',
		'',
		`Today's date is ${formatTodayLong()}. Your training data has a cutoff, so what`,
		'you recall about current versions, releases and events may be out of date —',
		'check anything time-sensitive rather than reciting it.'
	];

	if (opts.workingDir) {
		const root = opts.writeRoot?.trim();
		lines.push(
			'',
			'WORKING DIRECTORY:',
			`- You are in \`${opts.workingDir}\`. Every path you give a tool resolves against it.`,
			'- Use relative paths: `.` is this directory, `src/main.rs` is a file in it.',
			'- An absolute path works only if it points INSIDE this directory; anything',
			'  outside it, and any path containing `..`, is refused.'
		);
		if (root) {
			// Stricter than reads: writes must be relative AND under the root, so
			// an absolute path is refused here even when it points inside the
			// working directory. See isUnderWriteRoot.
			lines.push(
				`- You may only WRITE inside \`${root}\` (relative to the working directory).`,
				'  A write anywhere else is refused, and a write path must be relative —',
				'  an absolute one is refused even if it points inside the working directory.',
				'  The scratch folder below is the exception.'
			);
		}
		lines.push(...scratchPromptLines(opts.workingDir));
	}

	return lines.join('\n');
}

/**
 * The turn's tools, decided before the prompt when the turn uses the default
 * one: that prompt describes the tools the turn has, so a job's allowlist of
 * reads, or a remote guest's web tools, is not told about Python or email it
 * can't use. The loop gets the same list. Undefined with a prompt of its own.
 */
function defaultPromptTools(options: EphemeralTurnOptions): TurnTools | undefined {
	if (options.systemPrompt != null) return undefined;
	return resolveTurnTools({
		messages: [...(options.history ?? []), { role: 'user', content: options.userMessage }],
		workingDir: options.workingDir,
		deepResearch: options.deepResearch ?? false,
		visionSupported: options.visionSupported ?? true,
		interactive: options.interactive,
		toolAllowlist: options.toolAllowlist,
		forceFinalTool: options.forceFinalTool,
		feedback: options.feedback,
		conversationId: options.conversationId,
		keepFamilies: options.keepFamilies,
		backend: options.backend
	});
}

export async function runEphemeralTurn(
	options: EphemeralTurnOptions
): Promise<EphemeralTurnResult> {
	// Merged, not just concatenated: a remote guest's history can open with a
	// compaction summary of its own, and two system messages in a row are
	// rejected by strict chat templates (vLLM: "System message must be at the
	// beginning.").
	const turnTools = defaultPromptTools(options);
	const messages: ChatMessage[] = mergeLeadingSystemMessages([
		options.systemPrompt != null
			? {
					role: 'system',
					content:
						options.systemPrompt +
						ambientContextNote({
							workingDir: options.workingDir,
							writeRoot: options.writeRoot
						})
				}
			: buildSystemPrompt(options.workingDir, {
					guide: options.guidePrompt,
					deferred: turnTools?.deferredTools,
					offered: turnTools && offeredToolNames(turnTools)
				}),
		...(options.history ?? []),
		{ role: 'user', content: options.userMessage }
	]);

	// An explicit caller assertion wins; otherwise fall back to sniffing the user
	// message for binary-document keywords (the chat default).
	const expectsFileOutput =
		options.expectsFileOutput ??
		(!!options.workingDir && looksLikeFileOutputRequest(options.userMessage));

	return runTurnCore(
		{
			messages,
			turnTools,
			workingDir: options.workingDir,
			contextSize: options.contextSize,
			// Left undefined unless the caller pinned one: `buildLoopContext`
			// resolves the ceiling from settings for every entry point.
			maxResponseTokens: options.maxResponseTokens,
			scaleResponseToContext: options.scaleResponseToContext,
			maxIterations:
				options.maxIterations === undefined
					? options.deepResearch
						? 25
						: 10
					: options.maxIterations,
			deepResearch: options.deepResearch ?? false,
			expectsFileOutput,
			visionSupported: options.visionSupported ?? true,
			toolAllowlist: options.toolAllowlist,
			feedback: options.feedback,
			forceFinalTool: options.forceFinalTool,
			endTurnWhen: options.endTurnWhen,
			backend: options.backend,
			slot: options.slot,
			interactive: options.interactive,
			jobRunId: options.jobRunId,
			shellSandbox: options.shellSandbox,
			conversationId: options.conversationId,
			keepFamilies: options.keepFamilies,
			notebookChat: options.notebookChat,
			askUser: options.askUser,
			writeRoot: options.writeRoot,
			onUsageUpdate: options.onUsageUpdate,
			onCallStats: options.onCallStats,
			onContextManaged: options.onContextManaged,
			onReasoning: options.onReasoning,
			thinkingEnabled: options.thinkingEnabled,
			reasoningEffort: options.reasoningEffort,
			samplingSource: options.samplingSource,
			samplingParams: options.samplingParams,
			signal: options.signal,
			onCheckpoint: options.onCheckpoint,
			onSteering: options.onSteering,
			jobSubtasks: options.jobSubtasks,
			onSubtaskUpdate: options.onSubtaskUpdate,
			onToolStart: (call) => options.onToolStart?.(call),
			onToolEnd: (call, result, thumbDataUrl, artifacts, lintIssues) =>
				options.onToolEnd?.(call, result, thumbDataUrl, artifacts, lintIssues)
		},
		{
			onAssistantDelta: options.onAssistantDelta,
			finalize: (raw) => finalizeStreamText(raw).content,
			keepCutOffAnswer: options.keepCutOffAnswer
		}
	);
}
