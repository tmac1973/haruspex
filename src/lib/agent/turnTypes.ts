/**
 * The shapes a turn's progress takes in the window: its steps, why it
 * stopped, its model calls' stats, steering, and the checkpoints a turn
 * pauses at. Turns run in `haruspex-core`; these are how the window shows
 * and stores what they did.
 */

import type { Artifact, LintIssue } from '#lib/agent/tools/index.ts';
import type { FileDiff } from '#lib/code/diff.ts';
import type { SubtaskState } from '#lib/code/subtask.ts';

/** A message the user sends into a running turn. */
export interface SteeringMessage {
	text: string;
	/** Data URLs. */
	images?: string[];
	/** Said aloud in a conversation, so nobody is at the input box to send it again. */
	spoken?: true;
	/** Said over the reply: an answer that is being written ends there. */
	interrupts?: true;
}

/** Why a turn's loop called itself stuck. */
export type StuckReason = 'repeated_tool' | 'ping_pong' | 'error_streak';

/** What a turn pauses to ask: go on past its step limit, or past being stuck. */
export type CheckpointEvent =
	| { kind: 'step_limit'; stepsTaken: number; stepBudget: number; stepIncrement: number }
	| { kind: 'stuck'; reason: StuckReason; detail: string; stepsTaken: number };

/** What the user answers at a checkpoint. */
export type CheckpointDecision =
	| { action: 'continue'; extraSteps?: number; steering?: SteeringMessage }
	| { action: 'unlimited'; steering?: SteeringMessage }
	| { action: 'wrap_up' };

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
 *  - 'length'          the answer hit the response limit and is cut off.
 * All but 'complete' are surfaced as a "stopped" indicator in the chat log.
 */
export type AgentStopReason = 'complete' | 'max_iterations' | 'forced_stop' | 'capped' | 'length';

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
	 * Steering still queued when the turn ended, which the model never saw. Present only when non-empty, so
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
	 * Transient status shown on a running step while it works: run_python's
	 * "Installing plotly…", a picture's "Queued (2 ahead)… 8 s". Set from a
	 * tool's `onProgress`, or from core's `progress` step events, and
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
	/**
	 * A `delegate` call's subtask, on its step, so its card is saved with
	 * the session's steps.
	 */
	subtask?: SubtaskState;
}
