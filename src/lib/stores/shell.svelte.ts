/**
 * Shell sessions: each `ShellSession` owns one shell tab's in-memory chat
 * thread, sidebar state, and the `submit*` entry points that run an agent
 * turn against its PTY. A module-level registry tracks the open sessions and
 * which one is active.
 *
 * Everything here is intentionally session-scoped — closing the app drops the
 * chat threads, in both modes. The PTYs die on app close anyway, so persisting
 * a chat without its shell context would mislead. A coding session worth
 * keeping belongs in the Code tab ("Open in Code").
 *
 * The active terminal session (id + captured context + selection accessor) is
 * registered via `session.bindSession` when the Terminal component mounts.
 * That lets both the toolbar's "Submit to LLM" button and the sidebar's chat
 * input dispatch through the same code path without the pane having to plumb
 * the handle into multiple subtrees.
 */

import { prepareTurnSkills, skillsPromptSection } from '#lib/skills/turn.ts';
import { callRpc } from '#lib/ipc/transport.ts';
import { CONTINUE_PROMPT } from '#lib/chat/continuePrompt.ts';
import { knownShellProject, setRepoTrusted, shellProject } from '#lib/skills/project.ts';
import { renderSlashMessage } from '#lib/skills/content.ts';
import { knownTrustedRoot } from '#lib/slash/slash.ts';
import type { SkillDoc } from '#lib/ipc/gen/SkillDoc.ts';
import { agentsMdPromptSection } from '#lib/skills/agentsMd.ts';
import type { AgentsMd } from '#lib/ipc/gen/AgentsMd.ts';
import { isPtyBusy } from '#lib/stores/shellPtyBusy.svelte.ts';

import {
	mergeLeadingSystemMessages,
	unansweredNotice,
	withNotice,
	type ChatMessage
} from '#lib/api.ts';
import type { ShellContextResponse } from '#lib/ipc/gen/ShellContextResponse.ts';
import type {
	AgentStopReason,
	CheckpointDecision,
	CheckpointEvent,
	SearchStep
} from '#lib/agent/turnTypes.ts';
import { CheckpointGate, registerSessionCheckpointHandler } from '#lib/agent/checkpointGate.ts';
import { logDebug } from '#lib/debugLog.ts';
import { unansweredSteps } from '#lib/agent/steps.ts';
import { FAILED_STEP_RESULT, STOPPED_STEP_RESULT } from '#lib/code/commandResult.ts';
import { getSettings, turnReasoning } from '#lib/stores/settings.ts';
import type { ShellSelection } from '#lib/ipc/gen/ShellSelection.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import { remapIndexedRecords } from '#lib/agent/compaction.ts';
import type { CodeCompaction } from '#lib/code/session.ts';
import {
	SHELL_SUMMARY_PROMPT,
	compactionAfterTrim,
	shellModelThread
} from '#lib/shell/compaction.ts';
import { compactCodeThread, compactionDue } from '#lib/code/compaction.ts';
import { computeMessageStats, type MessageStats } from '#lib/stores/chat.svelte.ts';
import { errMessage } from '#lib/utils/error.ts';
import {
	buildShellSystemPrompt,
	shellTerminalNote,
	type ShellSessionContext
} from '#lib/shell/systemPrompt.ts';
import { classifyNestedSession, type NestedSession } from '#lib/shell/nestedSession.ts';
import {
	resetSessionApproval,
	SHELL_APPROVAL_KEY
} from '#lib/stores/codeCommandApproval.svelte.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { agentStopReason, awaitCoreTurn } from '#lib/stores/chat/coreDriver.ts';
import { toTurnHistory } from '#lib/stores/coreHistory.ts';
import type { ShellSendTurnRequest } from '#lib/ipc/gen/ShellSendTurnRequest.ts';
import type { ShellTurnOutcome } from '#lib/ipc/gen/ShellTurnOutcome.ts';
import type { TurnHistoryMessage } from '#lib/ipc/gen/TurnHistoryMessage.ts';
import { startShellHostedTurn } from '#lib/shell/hostedTurn.ts';
import { TerminalCommandWatch } from '#lib/shell/terminalCommand.ts';
import { shellTurnOutcome, withToolCalls, type ShellCoreTurn } from '#lib/shell/turnCalls.ts';
import { TurnText } from '#lib/shell/turnText.ts';
import { truncateCapturedOutput } from '#lib/shell/truncate.ts';
import {
	setWatchCompletionHandler,
	peekCompletedWatches,
	consumeWatches,
	clearWatchesForSession,
	buildWatchNotification
} from '#lib/shell/backgroundWatch.ts';
import { forgetUnwatchedForSession } from '#lib/shell/backgroundMemory.ts';
import { registerShellCommandOpener } from '#lib/code/shellBridge.ts';
import { hostCwd } from '#lib/agent/tools/_helpers.ts';
import { openCodeAt } from '#lib/code/bridge.ts';
import { openForCommand } from '#lib/shell/openForCommand.ts';
import { setActiveTab } from '#lib/stores/activeTab.svelte.ts';
import type { CapturedRegion } from '#lib/ipc/gen/CapturedRegion.ts';

export interface ShellSubmission {
	body: string;
	sessionContext: ShellSessionContext;
	currentCwd: string | null;
	recentHistory: string[];
	/** The ssh / container session the terminal is sitting in, if any. */
	nestedSession?: NestedSession | null;
	/** Optional user-attached image data URLs (drag-drop / paste). */
	images?: string[];
}

/** Why the assistant takes no message before the tab's terminal has started. */
export const SHELL_NOT_READY = 'Shell session not ready yet.';

export interface ActiveShellSession {
	sessionId: number;
	context: ShellSessionContext;
	getSelection: () => string;
	/** Re-spawn the bound terminal's PTY with the current settings (used by the
	 *  shell picker after changing the selected shell). */
	restart: () => Promise<void>;
	/** Serialized terminal-grid snapshot for cross-window scrollback handoff. */
	serialize: () => string;
}

function formatCapturedRegion(region: CapturedRegion, maxBytes: number): string {
	const cmd = region.commandLine.trim() || '(no command captured)';
	const {
		text: out,
		truncated: outputTruncated,
		originalBytes
	} = truncateCapturedOutput(region.output.trimEnd(), maxBytes);
	// A pending command is still running — no exit code yet, output is
	// whatever has been emitted so far.
	const meta = [
		region.pending ? 'still running, no exit code yet' : `exit ${region.exitCode ?? '?'}`
	];
	if (region.cwd) meta.push(`cwd ${region.cwd}`);
	// Two possible truncation sources:
	//   - region.truncated comes from the Rust output ring overflowing
	//     (very long-running command flushed past the 1 MiB session ring)
	//   - outputTruncated is our JS-side head+tail trim for context budget
	if (region.truncated) meta.push('ring overflow');
	if (outputTruncated) meta.push(`output trimmed from ${originalBytes} B`);
	return `$ ${cmd}\n${out}\n(${meta.join(', ')})`;
}

/**
 * Render the captures as a "Recent shell activity" block in chronological
 * order (oldest first). Empty array → empty string so the caller can just
 * concatenate. Each region's output is independently capped at
 * `maxBytesPerCapture` bytes — one huge dmesg doesn't poison the smaller
 * commands that ran alongside it.
 */
function formatRecentCommands(regions: CapturedRegion[], maxBytesPerCapture: number): string {
	if (regions.length === 0) return '';
	const blocks = regions.map((r) => formatCapturedRegion(r, maxBytesPerCapture)).join('\n\n');
	return `Recent shell activity (oldest first):\n\n${blocks}\n\n---\n\n`;
}

/**
 * One shell tab's worth of assistant state. All fields are `$state` so a
 * pane bound to this instance renders reactively; multiple instances are
 * fully independent (a background turn updates only its own thread).
 */
/** Rendered-thread bound: past this many prose bubbles, trim to the recent window. */
const THREAD_TRIM_AT = 40;
/** How many prose bubbles (user + assistant answers) the trim keeps. */
const THREAD_KEEP_PROSE = 8;

/** The message a submission adds: its text, with its pictures when it has any. */
function userMessage(payload: ShellSubmission): ChatMessage {
	return {
		role: 'user',
		content: payload.images?.length
			? [
					...(payload.body ? [{ type: 'text' as const, text: payload.body }] : []),
					...payload.images.map((url) => ({ type: 'image_url' as const, image_url: { url } }))
				]
			: payload.body
	};
}

/** A thread as one window gives it to another: its messages, and what is drawn with them. */
type ChatHandover = Pick<
	ShellSession,
	'messages' | 'messageSteps' | 'messageStats' | 'messageStops' | 'messageHistorySent'
>;

export class ShellSession {
	readonly id: string;
	name = $state('');
	/**
	 * When set, this session's Terminal attaches to an already-running PTY
	 * (re-attached from a detached window) instead of spawning a fresh one.
	 * Null for normally-created sessions.
	 */
	readonly attachPtyId: number | null;
	/**
	 * Directory this session's PTY starts in, read once when the pane's
	 * Terminal mounts. Set by the Chat tab's "Open in shell" handoff from the
	 * conversation's working directory; null means the Rust side's default
	 * ($HOME), which is what a normally-created shell gets. Not $state — it's
	 * assigned before the pane mounts and never changes after.
	 */
	initialCwd: string | null = null;
	/**
	 * The shell this tab runs, when not Settings' picker: a Code session's
	 * `open_in_shell` opens one in the session's WSL distro. Read with
	 * `initialCwd`, when the pane mounts; null follows the picker.
	 */
	initialSelection: ShellSelection | null = null;

	messages = $state<ChatMessage[]>([]);
	streamingContent = $state('');
	isSubmitting = $state(false);
	sidebarOpen = $state(false);
	lastError = $state<string | null>(null);
	composerFocused = $state(false);
	/**
	 * Text to put in the assistant box when the sidebar next mounts or sees
	 * it, then cleared: a notebook's Work through in Shell… drafts its
	 * message here for the user to read and send.
	 */
	composerSeed = $state<string | null>(null);
	searchSteps = $state<SearchStep[]>([]);
	messageSteps = $state<Record<number, SearchStep[]>>({});
	// Per-assistant-message tok/s timing, keyed by message index — drives the
	// generation-speed footer in the sidebar, mirroring the chat tab.
	messageStats = $state<Record<number, MessageStats>>({});
	// Per-assistant-message "the system stopped this turn" reason, keyed by
	// message index — drives the turn-limit / forced-stop indicator + Continue.
	messageStops = $state<Record<number, AgentStopReason>>({});
	// Shell-history-file lines that went into the system prompt for the turn a
	// user message started, keyed by that user message's index. Only populated
	// when the shellIncludeHistoryFile setting is on; drives the "history sent"
	// disclosure in the sidebar so the user can see exactly what left the app.
	messageHistorySent = $state<Record<number, string[]>>({});
	// Transient notice when the pre-send guard reduced history to fit the
	// model's context window. Cleared at the start of each turn.
	contextNotice = $state<string | null>(null);
	/** Active mid-turn step-limit or stuckness checkpoint awaiting user action. */
	checkpoint = $state<CheckpointEvent | null>(null);
	private checkpointGate = new CheckpointGate((e) => {
		this.checkpoint = e;
	});
	/**
	 * The summary standing in for the thread's older turns
	 * (`shell/compaction.ts`). The thread itself keeps every message.
	 */
	compaction = $state.raw<CodeCompaction | null>(null);
	/** A summary is being written before the turn starts. */
	compacting = $state(false);
	/** What the server counted for this thread's last call, for deciding to compact. */
	private lastUsage: { promptTokens: number; contextSize: number } | null = null;
	/**
	 * The repo's AGENTS.md as the last turn carried it, or as the next will
	 * after a turn wrote it (`/init`).
	 */
	agentsMd = $state<AgentsMd | null>(null);
	/** The trusted repo the last turn took instructions from. */
	projectRoot = $state<string | null>(null);
	/** The repo's instructions as the turn being built sends them to core. */
	private turnInstructions = '';
	integrationMarkerCount = $state(0);
	integrationCompletedCommands = $state(0);
	/**
	 * Full access: the assistant can run commands in this terminal and edit
	 * files (the code toolset, with the shell prompt plus a short addendum).
	 * Off is Read-only: it reads and suggests. Per-session toggle in the
	 * sidebar header, seeded from Settings → Shell's default.
	 */
	fullAccess = $state(getSettings().shellFullAccessDefault);
	// Per-session reasoning override (the sidebar Think toggle), seeded at
	// construction from the model's own choice, then Model defaults.
	thinkingEnabled = $state(turnReasoning(resolveBackendDescriptor()).thinking);
	/** The user's last message was said aloud in a conversation, so replies are spoken. */
	spoken = false;
	/** The turn that runs opened with such a message, so its reply is written to be heard. */
	aloud = false;
	/** What was said during the turn, until the turn takes it (`say`). */
	waiting = $state.raw<string[]>([]);
	/** What was said and never taken by a turn that the user stopped, for the input box. */
	returned = $state.raw<string[]>([]);
	/** Settles for the turn that runs: true once core has it, false if it ended before that. */
	private begun = Promise.resolve(false);
	private begin: (inCore: boolean) => void = () => {};
	/** What core knows the turn that runs as. */
	private runningAs: string | null = null;
	private abortController: AbortController | null = null;
	/** The turn core has run for the latest message, once it has started one. */
	private coreTurn: ShellCoreTurn | null = null;
	private activeSession: ActiveShellSession | null = null;
	private composerFocusFn: (() => void) | null = null;
	// Watermark for the per-message command auto-attach: the session's
	// `completed_total` (monotonic count of finished commands) as of the last
	// time we attached captured commands to a turn. On the next turn we only
	// attach commands completed *since* this, so the same terminal output isn't
	// re-sent verbatim every message (it's already in the chat history) —
	// without this, a vague follow-up like "what about now?" arrives buried
	// under a re-pasted dump of the previous commands, drowning out the actual
	// conversation. 0 = nothing attached yet this session.
	private lastAttachedCommandTotal = 0;
	// Byte watermark into the IN-FLIGHT command's output, the same idea one
	// level down. A long-lived foreground command — an `ssh` session, a REPL,
	// `docker exec -it` — is a single command whose output grows for as long as
	// it runs, so attaching "the pending region" re-sent the entire remote
	// session every turn. Worse than merely redundant: the per-capture budget
	// trim is head+tail, so half of it went on re-sending the ssh login banner
	// while the recent work being asked about got squeezed into the tail. This
	// records how far into that output we've already sent, so each turn carries
	// only what has arrived since. 0 = nothing sent yet (also the reset value:
	// a new command's own start clamps it on the Rust side).
	private lastPendingOutputEnd = 0;

	constructor(
		id: string,
		name: string,
		attachPtyId: number | null = null,
		fullAccess: boolean | null = null
	) {
		this.id = id;
		this.name = name;
		this.attachPtyId = attachPtyId;
		// A shell moved between windows keeps its mode rather than taking the
		// default again.
		if (fullAccess !== null) this.fullAccess = fullAccess;
	}

	/** Snapshot the chat thread for cross-window handoff (detach/re-attach). */
	serializeChat(): string {
		return JSON.stringify({
			messages: this.messages,
			messageSteps: this.messageSteps,
			messageStats: this.messageStats,
			messageStops: this.messageStops,
			messageHistorySent: this.messageHistorySent
		} satisfies ChatHandover);
	}

	/** Restore a chat thread handed off from another window. */
	hydrateChat(json: string | null): void {
		if (!json) return;
		try {
			const chat = JSON.parse(json) as ChatHandover;
			this.messages = chat.messages;
			this.messageSteps = chat.messageSteps;
			this.messageStats = chat.messageStats;
			this.messageStops = chat.messageStops;
			this.messageHistorySent = chat.messageHistorySent;
			// The summary isn't handed over: the whole thread goes, and the next
			// turn summarises again if it's due.
			this.compaction = null;
		} catch {
			// Corrupt stash — start with an empty thread rather than crashing.
		}
	}

	/**
	 * Adopt a thread handed over from the Chat tab ("Open in shell"). The
	 * caller passes an already-reshaped array (see `shell/chatHandoff.ts`);
	 * this just installs it and opens the sidebar so the user lands on the
	 * conversation rather than an empty assistant panel.
	 *
	 * The index-keyed sidecars (steps / stats / stops / history-sent) are
	 * deliberately NOT carried across: they're keyed by position in the chat
	 * tab's array, which the handoff filter renumbers, and what they render
	 * (tok/s footers, run_python artifacts) belongs to the other tab's turns.
	 */
	adoptChatThread = (messages: ChatMessage[]): void => {
		this.messages = messages;
		this.compaction = null;
		this.lastUsage = null;
		this.messageSteps = {};
		this.messageStats = {};
		this.messageStops = {};
		this.messageHistorySent = {};
		this.sidebarOpen = true;
	};

	get boundSessionId(): number | null {
		return this.activeSession?.sessionId ?? null;
	}

	/** What core knows this tab's turns by. A turn keeps its own when the terminal is restarted. */
	get coreSessionId(): string {
		return this.runningAs ?? String(this.boundSessionId ?? `shell-${this.name}`);
	}

	/**
	 * Should the terminal swallow the user's keystrokes right now?
	 *
	 * True only in the narrow window where typing is purely destructive: Full
	 * access, a turn in flight, and the agent NOT currently running a command.
	 * In that window the shell is sitting at a prompt, so anything typed either
	 * moves the ground under the agent's next command (a `cd` retargets it) or
	 * concatenates onto it — `pty-exec` injects `<command>\n` as a paste, so a
	 * half-typed `foo` turns `git status` into `foogit status`.
	 *
	 * Deliberately FALSE while the agent's command is running, preserving the
	 * existing invariant documented in Terminal.svelte: that command is the
	 * foreground process, so keystrokes reach its stdin, which is the only way
	 * to answer a sudo password, a [y/N] or a git credential prompt. Blocking
	 * there would deadlock the very commands most likely to need a human.
	 *
	 * Also false in Read-only, where the agent never drives the PTY and there
	 * is nothing to conflict with.
	 */
	get terminalInputBlocked(): boolean {
		return this.fullAccess && this.isSubmitting && !isPtyBusy(this.boundSessionId);
	}

	/** Snapshot the live terminal grid for cross-window scrollback handoff. */
	serializeTerminal(): string {
		return this.activeSession?.serialize() ?? '';
	}

	setSidebarOpen = (open: boolean): void => {
		this.sidebarOpen = open;
	};

	toggleSidebar = (): void => {
		this.sidebarOpen = !this.sidebarOpen;
	};

	toggleFullAccess = (): void => {
		this.fullAccess = !this.fullAccess;
		// Either way, clear any "allow all this session" command approval so
		// the guard re-arms.
		resetSessionApproval(SHELL_APPROVAL_KEY);
	};

	/**
	 * The WSL distro a Linux `cwd` of this tab is in: its own selection's, or
	 * the picker's. Null for a host folder (PowerShell, or Linux/macOS).
	 */
	private wslDistro(cwd: string): string | null {
		if (!cwd.startsWith('/')) return null;
		const sel = this.initialSelection ?? getSettings().shellSelection;
		return sel?.kind === 'wsl' ? sel.distro : null;
	}

	/**
	 * "Open in Code": a Code session rooted at the folder the terminal is in
	 * right now, shown in the Code tab. The thread here doesn't go with it.
	 * Rejects when the shell hasn't reported a folder, or no session opens.
	 */
	openInCode = async (): Promise<void> => {
		const live = await this.fetchLiveContext();
		const cwd = live?.currentCwd;
		if (!cwd) throw new Error("The shell hasn't reported its folder yet.");
		await openCodeAt(cwd, this.wslDistro(cwd));
	};

	/**
	 * Stop using the current repo's AGENTS.md and project skills, from the
	 * sidebar badge. Recorded like "Ignore them" in the trust prompt, so every
	 * shell in that repo stops; the next turn goes without them.
	 */
	ignoreProject = (): void => {
		if (!this.projectRoot) return;
		setRepoTrusted(this.projectRoot, false);
		this.projectRoot = null;
		this.agentsMd = null;
	};

	toggleThinking = (): void => {
		this.thinkingEnabled = !this.thinkingEnabled;
	};

	/**
	 * Poll the active session's marker / capture counts so the sidebar badge
	 * can show whether OSC 133 is firing AND whether the user has actually
	 * completed commands the auto-attach can grab. Cheap (single Tauri call,
	 * no Rust-side work beyond two vec scans).
	 */
	refreshIntegrationStatus = async (): Promise<void> => {
		if (!this.activeSession) {
			this.integrationMarkerCount = 0;
			this.integrationCompletedCommands = 0;
			return;
		}
		try {
			const res = await callRpc<ShellContextResponse>('shell_get_context', {
				sessionId: this.activeSession.sessionId
			});
			this.integrationMarkerCount = res.marker_count;
			this.integrationCompletedCommands = res.completed_commands;
		} catch {
			this.integrationMarkerCount = 0;
			this.integrationCompletedCommands = 0;
		}
	};

	bindSession = (session: ActiveShellSession): void => {
		this.activeSession = session;
		// Snapshot integration status right away so the sidebar badge reflects
		// the new PTY (zero markers after a restart, etc.).
		this.integrationMarkerCount = 0;
		this.integrationCompletedCommands = 0;
		void this.refreshIntegrationStatus();
	};

	/** Restart the bound terminal — used by the shell picker after changing the
	 *  selected shell. No-op if no terminal is bound. */
	restartActive = async (): Promise<void> => {
		try {
			await this.activeSession?.restart();
		} catch (e) {
			console.error('shell restart failed', e);
		}
	};

	unbindSession = (): void => {
		this.activeSession = null;
		this.integrationMarkerCount = 0;
		this.integrationCompletedCommands = 0;
	};

	/**
	 * Register a focus accessor for the assistant composer. Ctrl+` uses this
	 * to swap focus between the terminal and the chat input without the
	 * sidebar component having to expose its own ref.
	 */
	bindComposer = (focus: () => void): void => {
		this.composerFocusFn = focus;
	};

	unbindComposer = (): void => {
		this.composerFocusFn = null;
	};

	focusComposer = (): void => {
		this.composerFocusFn?.();
	};

	setComposerFocused = (focused: boolean): void => {
		this.composerFocused = focused;
	};

	isComposerFocused = (): boolean => {
		return this.composerFocused;
	};

	newChat = (): void => {
		if (this.isSubmitting) return;
		this.messages = [];
		this.compaction = null;
		this.lastUsage = null;
		this.streamingContent = '';
		this.searchSteps = [];
		this.messageSteps = {};
		this.messageStats = {};
		this.messageStops = {};
		this.messageHistorySent = {};
		this.lastError = null;
		this.contextNotice = null;
		// The new thread carries none of the old one's history, so the in-flight
		// command's output has to be sent from the start again.
		this.lastPendingOutputEnd = 0;
		// A fresh chat is a fresh session: re-arm the per-command approval so an
		// earlier "allow for this session" doesn't carry into the new chat.
		resetSessionApproval(SHELL_APPROVAL_KEY);
	};

	cancelTurn = (): void => {
		this.checkpointGate.cancel();
		this.abortController?.abort();
	};

	/** Resolve an active mid-turn step-limit or stuckness checkpoint. */
	resolveCheckpoint = (decision: CheckpointDecision): void => {
		if (decision.action !== 'wrap_up' && decision.steering) this.spoken = false;
		this.checkpointGate.resolve(decision);
	};

	/**
	 * Pull cwd + recent history from the live shell at the moment of
	 * submission. Each call hits the Rust side; cheap enough to do per turn
	 * and avoids the staleness that would creep in if we cached.
	 */
	private fetchLiveContext = async (): Promise<{
		currentCwd: string | null;
		recentHistory: string[];
		completedTotal: number;
		nestedSession: NestedSession | null;
	} | null> => {
		if (!this.activeSession) return null;
		const ctxRes = await callRpc<ShellContextResponse>('shell_get_context', {
			sessionId: this.activeSession.sessionId
		});
		// The shell *history file* (~/.bash_history etc.) spans other terminals
		// and previous sessions, so it's gated behind a Settings → Shell switch
		// (on by default; the sidebar disclosure shows exactly what was sent).
		const history = getSettings().shellIncludeHistoryFile
			? await callRpc<string[]>('shell_get_recent_history', {
					sessionId: this.activeSession.sessionId,
					limit: 10
				})
			: [];
		// If the user has stepped onto another host (or into a container), the
		// cwd above froze at whatever the local shell last reported and the file
		// tools no longer describe what the terminal shows. The prompt has to say
		// so, so classify the in-flight command every turn.
		const pending = await callRpc<string | null>('shell_pending_command', {
			sessionId: this.activeSession.sessionId
		}).catch(() => null);
		return {
			currentCwd: ctxRes.current_cwd,
			recentHistory: history,
			completedTotal: ctxRes.completed_total,
			nestedSession: classifyNestedSession(pending)
		};
	};

	/**
	 * Shared preamble for the composer submit paths: refuse while a turn is
	 * in flight, require a live session (surfacing the not-ready error), and
	 * fetch the live terminal context + the attach limit. Returns null when
	 * submission can't proceed.
	 */
	private prepareSubmit = async (): Promise<{
		session: NonNullable<ShellSession['activeSession']>;
		live: NonNullable<Awaited<ReturnType<ShellSession['fetchLiveContext']>>>;
		limit: number;
	} | null> => {
		if (this.isSubmitting) return null;
		const session = this.activeSession;
		if (!session) {
			this.lastError = SHELL_NOT_READY;
			return null;
		}
		const live = await this.fetchLiveContext();
		if (!live) return null;
		return { session, live, limit: Math.max(0, getSettings().shellHistoryTurnsForPrompt) };
	};

	/**
	 * Fetch the last `count` captured command regions (plus any pending
	 * region) for a session; [] when attaching is disabled entirely
	 * (`enabled` = the user's limit is 0).
	 */
	private loadRecent = async (
		sessionId: number,
		count: number,
		enabled: boolean,
		options: { resumePending?: boolean } = {}
	): Promise<CapturedRegion[]> => {
		if (!enabled) return [];
		const { resumePending = true } = options;
		const regions = await callRpc<CapturedRegion[]>('shell_get_recent_commands', {
			sessionId,
			limit: count,
			pendingFrom: resumePending ? this.lastPendingOutputEnd : 0
		});
		const pending = regions.find((r) => r.pending);
		if (pending) this.lastPendingOutputEnd = pending.outputEnd;
		// A pending region with nothing new since the last turn carries no
		// information — drop it rather than emit an empty "$ ssh box" block.
		return regions.filter((r) => !r.pending || r.output.trim().length > 0);
	};

	/**
	 * Submit a chat message from the sidebar composer. The user's text is
	 * automatically prefixed with the last N captured commands (N from
	 * settings.shellHistoryTurnsForPrompt) so the agent has fresh context
	 * without the user having to copy-paste anything.
	 */
	submitChatMessage = async (
		text: string,
		images: string[] = [],
		/** A skill the user ran with `/name`, sent ahead of what they typed. */
		skill?: SkillDoc,
		/** It was said aloud in a conversation. */
		spoken = false
	): Promise<boolean> => {
		const trimmed = text.trim();
		if (!trimmed && images.length === 0) return false;
		const pre = await this.prepareSubmit();
		if (!pre) return false;
		this.spoken = spoken;
		const { session, live, limit } = pre;
		// Only attach *completed* commands that finished since our last attach —
		// anything older is already in the chat history, so re-sending it just
		// buries the new question. Cap at the user's configured limit.
		const newCommands = Math.max(0, live.completedTotal - this.lastAttachedCommandTotal);
		const attachCount = Math.min(limit, newCommands);
		// Fetch whenever attaching is enabled at all (limit > 0), not only when a
		// command just completed: the user may be sitting *inside* an in-flight
		// command — an `ssh` session, a `python`/`psql` REPL, `docker exec -it` —
		// which emits a C (output-start) marker but no D until it exits, so it
		// never bumps completedTotal. Its output-so-far is the terminal scrollback
		// the user is almost certainly asking about. `shell_get_recent_commands`
		// returns that pending region in addition to the `attachCount` completed
		// ones (with attachCount === 0 it returns just the pending region), so a
		// question asked mid-ssh-session no longer arrives with nothing attached.
		const recent = await this.loadRecent(session.sessionId, attachCount, limit > 0);
		// Advance the watermark past every finished command (even any we skipped
		// over because of the limit) so they aren't re-attached next turn.
		this.lastAttachedCommandTotal = live.completedTotal;
		const maxBytesPerCapture = Math.max(0, getSettings().shellMaxBytesPerCapture);
		const request = skill ? renderSlashMessage(skill, trimmed) : trimmed;
		const body = `${formatRecentCommands(recent, maxBytesPerCapture)}${request}`;
		const payload: ShellSubmission = {
			body,
			sessionContext: session.context,
			currentCwd: live.currentCwd,
			recentHistory: live.recentHistory,
			nestedSession: live.nestedSession,
			images
		};
		return this.submitShell(payload, spoken);
	};

	/**
	 * Send what was said aloud in a conversation. While a turn runs it is for
	 * that turn's next model call, and what no call takes is the next message.
	 * What `interrupts` was said over the reply: an answer that is still being
	 * written ends there. Resolves when the new turn has ended, or when core has
	 * the words. False when it couldn't be sent.
	 */
	say = async (text: string, interrupts = false): Promise<boolean> => {
		const words = text.trim();
		if (!words) return false;
		if (!this.isSubmitting && (await this.submitChatMessage(words, [], undefined, true)))
			return true;
		// Not sent: another message got in first, or there is no terminal.
		if (!this.isSubmitting) return false;
		this.spoken = true;
		if (this.checkpoint) {
			this.checkpointGate.resolve({ action: 'continue', steering: { text: words } });
			return true;
		}
		this.waiting = [...this.waiting, words];
		if (!(await this.begun)) return true;
		// Refused, the turn has just ended in core. Its end is on its way here,
		// and makes this the next message.
		await rpc
			.shell_steer_turn({
				sessionId: this.coreSessionId,
				message: words,
				...(interrupts ? { interrupts } : {})
			})
			.catch((e: unknown) => console.warn('shell: steering was not delivered:', errMessage(e)));
		return true;
	};

	/** What the ended turn never took: the next message, or back to the box after Stop. */
	private passOnWaiting(stopped: boolean): void {
		const left = this.waiting;
		this.waiting = [];
		if (left.length === 0) return;
		const giveBack = () => (this.returned = [...this.returned, ...left]);
		if (stopped) {
			giveBack();
			return;
		}
		void this.say(left.join('\n\n'))
			.catch((e: unknown) => {
				console.warn('shell: spoken words were not sent:', errMessage(e));
				return false;
			})
			.then((sent) => {
				if (!sent) giveBack();
			});
	}

	/** Take what was given back for the input box, clearing it. */
	takeReturned = (): string[] => {
		const back = this.returned;
		this.returned = [];
		return back;
	};

	/**
	 * Add a note to the thread without a model call — what `/skills` answers
	 * with. An assistant message, so it reads as a reply.
	 */
	addLocalNote = (text: string): void => {
		if (this.isSubmitting) return;
		this.messages = [...this.messages, { role: 'assistant', content: text }];
	};

	/**
	 * The trusted repo whose project skills `/name` may run here: Full access
	 * only, like the skills a turn lists, and never by asking — a repo not
	 * yet answered for gets its prompt from the first turn.
	 */
	slashProjectRoot = async (): Promise<string | null> => {
		if (!this.fullAccess) return null;
		const live = await this.fetchLiveContext();
		return knownTrustedRoot(hostCwd(live?.currentCwd ?? null));
	};

	/** Resume after a turn-limit / forced stop — the button on the stop
	 *  indicator. Same as the user typing "continue". */
	continueTurn = async (): Promise<void> => {
		await this.submitChatMessage(CONTINUE_PROMPT);
	};

	/**
	 * Deliver "your watched background command finished" as a follow-up turn —
	 * but only when the session is idle. If a turn is running, the completed
	 * watches stay queued and this is retried after it ends (submitShell's
	 * finally). Batches everything finished into one notification turn.
	 */
	tryFlushWatchNotifications = async (): Promise<void> => {
		const ptyId = this.boundSessionId;
		if (ptyId == null || this.isSubmitting || !this.activeSession) return;
		const completed = peekCompletedWatches(ptyId);
		if (completed.length === 0) return;
		// Reading each log tail is async; if a real turn slips in meanwhile, leave
		// the watches queued (don't consume) and bail — they flush after it.
		const body = await buildWatchNotification(completed);
		const sess = this.activeSession;
		if (this.isSubmitting || !sess) return;
		const live = await this.fetchLiveContext();
		if (this.isSubmitting) return;
		consumeWatches(completed.map((w) => w.id));
		this.sidebarOpen = true;
		await this.submitShell({
			body,
			sessionContext: sess.context,
			currentCwd: live?.currentCwd ?? null,
			recentHistory: live?.recentHistory ?? [],
			nestedSession: live?.nestedSession ?? null
		});
	};

	/**
	 * Submit the last N captured commands (and their output) with NO question
	 * text — the sidebar's "submit context" button and the F4 hotkey. The agent
	 * is expected to deduce what to do from the chat history. No-op when nothing
	 * has been captured yet.
	 */
	submitRecentCommands = async (): Promise<void> => {
		const pre = await this.prepareSubmit();
		if (!pre) return;
		const { session, live, limit } = pre;
		// The explicit dump deliberately ignores both dedup watermarks: the user
		// pressed "submit context" to send what's on screen NOW, including the
		// in-flight command's output from its start.
		const recent = await this.loadRecent(session.sessionId, limit, limit > 0, {
			resumePending: false
		});
		if (recent.length === 0) {
			this.sidebarOpen = true;
			this.lastError =
				limit > 0
					? 'No captured commands to submit yet — run something in the terminal first.'
					: 'Recent-command attaching is disabled (Settings → Shell sets it to 0).';
			return;
		}
		this.spoken = false;
		// This is an explicit dump, so it sends regardless of the dedup
		// watermark — but advance the watermark past it so the composer's
		// auto-attach doesn't immediately re-send the same commands next turn.
		this.lastAttachedCommandTotal = live.completedTotal;
		const maxBytesPerCapture = Math.max(0, getSettings().shellMaxBytesPerCapture);
		// Reuse the same preamble format as submitChatMessage (marker + blocks +
		// trailing "---" separator) so the sidebar renders it as the collapsible
		// shell-activity block; there's just no question after the separator.
		const body = formatRecentCommands(recent, maxBytesPerCapture);

		await this.submitShell({
			body,
			sessionContext: session.context,
			currentCwd: live.currentCwd,
			recentHistory: live.recentHistory,
			nestedSession: live.nestedSession
		});
	};

	/**
	 * Bound the RENDERED thread. The context-budget fitter bounds what's sent
	 * to the model, but nothing bounded what stayed mounted in the sidebar —
	 * a marathon Full-access session accumulated every bubble, step row, and
	 * tool payload until each scroll reflow got slower and the UI froze.
	 *
	 * Mirrors the chat tab's compaction reshape (keep a recent window, remap
	 * the index-keyed records), minus the LLM summary: the cut point is the
	 * Nth-from-last prose bubble, and everything from there on — including
	 * that window's interleaved tool_call/result pairs, which "Continue"
	 * replays — survives intact. Older messages (and their messageSteps
	 * payloads: 16KB command outputs, thumbnails, artifacts) are dropped and
	 * become collectable.
	 */
	private trimThreadIfNeeded(): void {
		// The calls and results between them are not drawn, so they don't count.
		const proseIdxs = this.messages
			.map((m, i) => (m.role === 'user' || (m.role === 'assistant' && !m.tool_calls) ? i : -1))
			.filter((i) => i >= 0);
		if (proseIdxs.length < THREAD_TRIM_AT) return;
		const cutIdx = proseIdxs[proseIdxs.length - THREAD_KEEP_PROSE];
		const kept = this.messages.slice(cutIdx);
		const note: ChatMessage = {
			role: 'system',
			content:
				`[Older shell-assistant history trimmed (${proseIdxs.length - THREAD_KEEP_PROSE} messages) to keep the UI ` +
				`responsive. The terminal scrollback still has the full session.]`
		};
		this.compaction = compactionAfterTrim(this.compaction, cutIdx);
		this.rewriteThread([note, ...kept]);
	}

	/**
	 * Replace the thread with `next`, made of its own messages and new ones. The
	 * records keyed by message INDEX move with their messages, or they render
	 * under the wrong bubbles (the chat tab learned this the hard way).
	 */
	private rewriteThread(next: ChatMessage[]): void {
		const moved = <T>(records: Record<number, T>) =>
			remapIndexedRecords(this.messages, next, records);
		this.messageSteps = moved(this.messageSteps);
		this.messageStats = moved(this.messageStats);
		this.messageStops = moved(this.messageStops);
		this.messageHistorySent = moved(this.messageHistorySent);
		this.messages = next;
	}

	/**
	 * The outgoing prompt for one turn: a freshly-built system prompt in front
	 * of the thread as it stands.
	 *
	 * Merged rather than concatenated, because the thread can open with a
	 * system message of its own — the "moved here from the Chat tab" note, or
	 * a history-trim note — and two system messages in a row are rejected by
	 * strict chat templates (vLLM answers `400 System message must be at the
	 * beginning.`). Folding happens here, on the outgoing copy only, so the
	 * sidebar still renders those notes as their own entries.
	 */
	private async buildTurnMessages(payload: ShellSubmission): Promise<ChatMessage[]> {
		// Both modes take AGENTS.md from the repo the shell is in — "how do I run
		// the tests?" is a troubleshooting question too — and the first turn in a
		// repo with AGENTS.md or project skills asks to trust it. Project skills
		// mostly drive edits and commands, so only Full access lists them.
		const project = await shellProject(hostCwd(payload.currentCwd));
		this.agentsMd = project.agentsMd;
		this.projectRoot = project.root;
		this.turnInstructions = agentsMdPromptSection(project.agentsMd).trim();
		const skills = await prepareTurnSkills({
			projectRoot: this.fullAccess ? project.root : null,
			codeMode: this.fullAccess
		});
		const systemPrompt = buildShellSystemPrompt({
			sessionContext: payload.sessionContext,
			skillsSection: skillsPromptSection(skills),
			projectInstructions: agentsMdPromptSection(project.agentsMd),
			fullAccess: this.fullAccess
		});
		// The terminal's live state rides on the newest message, sent but not
		// saved, so the prompt before it stays what the server has cached.
		const note = shellTerminalNote({
			currentCwd: payload.currentCwd,
			recentHistory: payload.recentHistory,
			nestedSession: payload.nestedSession ?? null,
			fullAccess: this.fullAccess
		});
		const notice = [unansweredNotice(this.messages), note].filter(Boolean).join('\n\n');
		const view = shellModelThread(this.messages, this.compaction);
		const thread = notice ? withNotice(view, notice) : view;
		return mergeLeadingSystemMessages([systemPrompt, ...thread]);
	}

	/**
	 * Summarise the thread's older turns before the turn, when it has grown to
	 * where it is due (`compactionDue`). Core fits each prompt to the window by
	 * dropping the oldest turns, the user's answers among them; the summary
	 * keeps what they said. A failure is logged and the turn goes on.
	 */
	private async compactIfDue(
		prompt: ChatMessage[],
		contextSize: number,
		calibrationKey: string | undefined,
		signal: AbortSignal
	): Promise<void> {
		const last = this.lastUsage?.contextSize === contextSize ? this.lastUsage.promptTokens : 0;
		if (!compactionDue(prompt, contextSize, last, calibrationKey)) return;
		this.compacting = true;
		try {
			const next = await compactCodeThread({
				messages: this.messages,
				compaction: this.compaction,
				backend: null,
				contextSize,
				signal,
				prompt: SHELL_SUMMARY_PROMPT
			});
			if (next) {
				this.compaction = next;
				this.contextNotice = 'Earlier turns were summarised to make room.';
			}
		} catch (e) {
			if (signal.aborted) throw e;
			logDebug('shell', 'compaction failed', { error: errMessage(e) });
		} finally {
			this.compacting = false;
		}
	}

	/**
	 * After a turn saved the repo's AGENTS.md (`/init`). The badge shows what
	 * the turn started with, which didn't have the file, so read it again.
	 * Never the trust prompt: approving the file already trusted a repo nobody
	 * had asked about, and an earlier "no" stands.
	 */
	private async showWrittenAgentsMd(): Promise<void> {
		const live = await this.fetchLiveContext().catch(() => null);
		const project = await knownShellProject(hostCwd(live?.currentCwd ?? null));
		this.projectRoot = project.root;
		this.agentsMd = project.agentsMd;
	}

	/**
	 * Watch `sessionId`'s checkpoints. What the user tells the turn at one goes
	 * in the thread there and then, after what the turn did before it, so the
	 * steps that follow come under it.
	 */
	private watchCheckpoints(sessionId: string, signal: AbortSignal, text: TurnText): () => void {
		return registerSessionCheckpointHandler(sessionId, async (event, withdrawn) => {
			const decision = await this.checkpointGate.prompt(event, signal, withdrawn);
			// Core is sent the text alone (`approvalRouter.ts`).
			const said = decision.action !== 'wrap_up' ? decision.steering?.text?.trim() : '';
			if (said) this.hear([said], text);
			return decision;
		});
	}

	/** The user's words during the turn, after what the turn did before it had them. */
	private hear(words: string[], text: TurnText): void {
		this.commitReply(text.take());
		this.messages = [
			...this.messages,
			...words.map((content) => ({ role: 'user' as const, content }))
		];
	}

	/** The turn took the next `count` of the words that wait, oldest first. */
	private steeringTaken(count: number, text: TurnText): void {
		const taken = this.waiting.slice(0, count);
		if (taken.length === 0) return;
		this.waiting = this.waiting.slice(taken.length);
		this.hear(taken, text);
	}

	/** What core is sent to run this turn. */
	private turnRequest(
		payload: ShellSubmission,
		sessionId: string,
		history: TurnHistoryMessage[],
		notice: string | null
	): ShellSendTurnRequest {
		const images = payload.images ?? [];
		return {
			sessionId,
			content: notice ? `[Note from Haruspex] ${notice}\n\n${payload.body}` : payload.body,
			cwd: payload.currentCwd ?? '',
			osName:
				payload.sessionContext.os ||
				(typeof navigator !== 'undefined' ? navigator.platform : 'linux'),
			shellKind: payload.sessionContext.shellName || 'bash',
			fullAccess: this.fullAccess,
			terminalState: {
				cwd: payload.currentCwd ?? null,
				lastCommand: payload.recentHistory.at(-1) ?? null,
				lastExitCode: null,
				recentOutput: payload.recentHistory.length ? payload.recentHistory.join('\n') : null,
				foregroundProcess: payload.nestedSession?.command ?? null
			},
			history,
			images: images.length > 0 ? images : null,
			thinkingEnabled: this.thinkingEnabled,
			projectInstructions: this.turnInstructions || null,
			...(this.aloud ? { spoken: true } : {})
		};
	}

	/**
	 * Move what the turn has done since the last user message into the thread:
	 * `answer`, with the steps before it. Steps with nothing said after them
	 * stay on that user message. Returns the new message's index, or null when
	 * there was nothing to say.
	 */
	private commitReply(answer: string): number | null {
		const steps = this.searchSteps.filter((st) => st.status === 'done');
		const said = answer.trim() !== '';
		const at = said ? this.messages.length : this.messages.length - 1;
		if (steps.length > 0) this.messageSteps = { ...this.messageSteps, [at]: steps };
		this.searchSteps = [];
		this.streamingContent = '';
		if (!said) return null;
		this.messages = [...this.messages, { role: 'assistant', content: answer }];
		return at;
	}

	/**
	 * Keep the turn's answer, with its speed and, when core stopped it, why,
	 * and what the turn ran (`ran`) for later turns.
	 */
	private commitAnswer(
		answer: string,
		stats: MessageStats | null,
		stop: AgentStopReason | null,
		opening: number,
		ran: ShellTurnOutcome | null
	): void {
		const at = this.commitReply(answer);
		if (at !== null && stats) this.messageStats = { ...this.messageStats, [at]: stats };
		if (at !== null && stop) this.messageStops = { ...this.messageStops, [at]: stop };
		if (ran) this.rewriteThread(withToolCalls(this.messages, opening, ran, false));
		this.trimThreadIfNeeded();
	}

	/** Run the turn in `haruspex-core`, hosting the window's tools for it. */
	private async runCoreTurn(
		payload: ShellSubmission,
		turnMessages: ChatMessage[],
		signal: AbortSignal
	): Promise<void> {
		const descriptor = resolveBackendDescriptor();
		const contextSize = descriptor.contextSize;
		const opening = this.messages.length - 1;
		await this.compactIfDue(turnMessages, contextSize, descriptor.calibrationKey, signal);
		const sessionId = (this.runningAs = this.coreSessionId);
		// The summary and what follows it, less the message this turn sends.
		const thread = $state.snapshot(this.messages) as ChatMessage[];
		const history = toTurnHistory(shellModelThread(thread, this.compaction).slice(0, -1));
		// Core builds the prompt from `history` and `content`, not `turnMessages`:
		// a stopped or failed turn left its request unanswered, and without this
		// the model answers it again.
		const notice = unansweredNotice(thread);
		const text = new TurnText();
		const unregisterCheckpoint = this.watchCheckpoints(sessionId, signal, text);
		const hosted = startShellHostedTurn({
			sessionId,
			messages: turnMessages,
			fullAccess: this.fullAccess,
			cwd: payload.currentCwd ?? null,
			ptyId: this.boundSessionId ?? null,
			name: () => this.name,
			images: payload.images ?? []
		});
		const terminal = new TerminalCommandWatch(this.boundSessionId ?? null);
		const startedAt = Date.now();
		let completionTokens = 0;
		let stop: AgentStopReason | null = null;
		let wroteAgentsMd = false;
		try {
			const streamed = await awaitCoreTurn({
				sessionId,
				signal,
				startTurn: async () => {
					const req = this.turnRequest(payload, sessionId, history, notice);
					const { turnId } = await rpc.shell_send_turn({ req, desktop: hosted.desktop });
					this.coreTurn = { sessionId, turnId };
					this.begin(true);
					return turnId;
				},
				cancelTurn: () => rpc.shell_cancel_turn({ sessionId }),
				isRunning: (turnId) => rpc.shell_turn_running({ sessionId, turnId }),
				onDelta: () => {},
				onRound: (round) => (this.streamingContent = text.onRound(round)),
				onToolStep: (step) => {
					const before = this.searchSteps.length;
					this.searchSteps = text.place(this.searchSteps, step);
					// The step has the text that was streaming.
					if (this.searchSteps.length > before) this.streamingContent = '';
					// The tool is named as a string: importing its module registers tools.
					if (step.toolName === 'write_agents_md' && step.status !== 'running')
						wroteAgentsMd = true;
					terminal.onStep(step);
				},
				onUsage: (u) => {
					this.lastUsage = { promptTokens: u.promptTokens, contextSize };
					completionTokens = u.completionTokens;
				},
				onSteeringTaken: (count) => this.steeringTaken(count, text),
				onContextNotice: (detail) => (this.contextNotice = detail),
				onComplete: (reason) => (stop = agentStopReason(reason))
			});
			const elapsedMs = Date.now() - startedAt;
			const stats = computeMessageStats({ durationMs: elapsedMs, completionTokens }, elapsedMs);
			const ran = await shellTurnOutcome(this.coreTurn);
			this.commitAnswer(text.answer(streamed), stats, stop, opening, ran);
			if (wroteAgentsMd) await this.showWrittenAgentsMd();
		} finally {
			terminal.end();
			unregisterCheckpoint();
			hosted.end();
		}
	}

	/**
	 * Lower-level entry: append a user turn with the given body and run one
	 * agent iteration. The system prompt is rebuilt every call so the freshest
	 * session context lands in it. `aloud`: it was said in a conversation. False
	 * when another turn runs.
	 */
	submitShell = async (payload: ShellSubmission, aloud = false): Promise<boolean> => {
		if (this.isSubmitting) return false;
		this.lastError = null;
		this.aloud = aloud;
		this.begun = new Promise((r) => (this.begin = r));

		this.sidebarOpen = true;
		this.isSubmitting = true;
		this.streamingContent = '';
		this.searchSteps = [];
		this.contextNotice = null;
		this.coreTurn = null;

		this.messages = [...this.messages, userMessage(payload)];
		const opening = this.messages.length - 1;
		if (payload.recentHistory.length) {
			this.messageHistorySent = {
				...this.messageHistorySent,
				[opening]: payload.recentHistory
			};
		}

		// Stop works from here on, while the turn is built too.
		const abort = new AbortController();
		this.abortController = abort;
		try {
			const turnMessages = await this.buildTurnMessages(payload);
			abort.signal.throwIfAborted();
			await this.runCoreTurn(payload, turnMessages, abort.signal);
		} catch (e) {
			const msg = errMessage(e);
			const stopped = abort.signal.aborted || msg.includes('Aborted');
			// The turn's steps stay on the message it answered, not lost below.
			const kept = unansweredSteps(
				this.messages,
				this.searchSteps,
				stopped ? STOPPED_STEP_RESULT : FAILED_STEP_RESULT
			);
			if (kept) this.messageSteps = { ...this.messageSteps, [kept.at]: kept.steps };
			this.searchSteps = [];
			this.streamingContent = '';
			if (stopped) {
				this.lastError = 'Cancelled.';
			} else {
				this.lastError = msg;
				logDebug('shell', 'submit failed', { error: msg });
			}
			const ran = await shellTurnOutcome(this.coreTurn);
			if (ran) this.rewriteThread(withToolCalls(this.messages, opening, ran, stopped));
		} finally {
			this.checkpointGate.cancel();
			this.streamingContent = '';
			this.searchSteps = [];
			this.isSubmitting = false;
			this.abortController = null;
			this.runningAs = null;
			this.begin(false);
			this.passOnWaiting(abort.signal.aborted);
			// A watched background command may have finished while this turn ran;
			// deliver its notification now that we're idle (deferred so this turn
			// fully unwinds first).
			queueMicrotask(() => void this.tryFlushWatchNotifications());
		}
		return true;
	};
}

// --- registry -------------------------------------------------------------

let nextSessionNum = 1;
const sessions = $state<ShellSession[]>([]);
let activeShellId = $state<string | null>(null);

// When a watched background command finishes, route the notification to the
// session that owns its PTY (it queues a follow-up turn once idle).
setWatchCompletionHandler((ptySessionId) => {
	const session = sessions.find((s) => s.boundSessionId === ptySessionId);
	void session?.tryFlushWatchNotifications();
});

// The Code tab's way into a terminal (`open_in_shell`, the command card's
// Open in Shell): a new tab here, at the Code session's folder.
registerShellCommandOpener((req) =>
	openForCommand(req, {
		create: createShellSession,
		isOpen: (id) => sessions.some((s) => s.id === id),
		show: (id) => {
			setActiveShell(id);
			setActiveTab('shell');
		}
	})
);

export function getShellSessions(): ShellSession[] {
	return sessions;
}

/** Whether any Shell assistant turn is running (or waiting on someone). */
export function anyShellTurnRunning(): boolean {
	return sessions.some((s) => s.isSubmitting);
}

export function getActiveShellId(): string | null {
	return activeShellId;
}

export function getActiveShellSession(): ShellSession | null {
	if (activeShellId === null) return null;
	return sessions.find((s) => s.id === activeShellId) ?? null;
}

export function setActiveShell(id: string): void {
	if (sessions.some((s) => s.id === id)) activeShellId = id;
}

/**
 * Spawn a new shell session (frontend state only — the PTY is created when
 * the pane's Terminal mounts). Becomes the active session.
 */
export function createShellSession(): ShellSession {
	const num = nextSessionNum++;
	const session = new ShellSession(`shell-${num}`, `Shell ${num}`);
	sessions.push(session);
	activeShellId = session.id;
	return session;
}

/**
 * Close a shell session for good: abort any in-flight turn and kill the PTY.
 * The Terminal no longer kills on unmount (so detach can keep the PTY alive),
 * so the kill is explicit here. If the closed session was active, activate a
 * neighbour.
 */
export function closeShellSession(id: string): void {
	const idx = sessions.findIndex((s) => s.id === id);
	if (idx < 0) return;
	const session = sessions[idx];
	session.cancelTurn();
	const ptyId = session.boundSessionId;
	if (ptyId != null) {
		clearWatchesForSession(ptyId);
		forgetUnwatchedForSession(ptyId);
		void callRpc('shell_kill', { sessionId: ptyId }).catch(() => {});
	}
	dropSession(idx, id);
}

/**
 * Detach a session out of this window WITHOUT killing the PTY — the caller
 * (windows.ts) has already stashed the chat and opened the detached window
 * that will take over the live shell.
 */
export function detachShellSession(id: string): void {
	const idx = sessions.findIndex((s) => s.id === id);
	if (idx < 0) return;
	// Cancel any in-flight turn: it's running in this window's JS / inference
	// slot and can't follow the session to the new window.
	sessions[idx].cancelTurn();
	const ptyId = sessions[idx].boundSessionId;
	if (ptyId != null) {
		clearWatchesForSession(ptyId);
		forgetUnwatchedForSession(ptyId);
	}
	dropSession(idx, id);
}

/**
 * Adopt a PTY handed back from a detached window: create a fresh session that
 * attaches to the existing PTY and re-hydrate its stashed chat thread.
 * `fullAccess` is the mode it had there; null takes the default.
 * No-op if a session for that PTY is already present.
 */
export function reattachShellSession(
	ptyId: number,
	name?: string,
	fullAccess: boolean | null = null
): ShellSession | null {
	if (sessions.some((s) => s.attachPtyId === ptyId || s.boundSessionId === ptyId)) return null;
	const num = nextSessionNum++;
	const session = new ShellSession(`shell-${num}`, name || `Shell ${num}`, ptyId, fullAccess);
	void callRpc<string | null>('shell_take_chat', { sessionId: ptyId })
		.then((json) => session.hydrateChat(json))
		.catch(() => {});
	sessions.push(session);
	activeShellId = session.id;
	return session;
}

function dropSession(idx: number, id: string): void {
	sessions.splice(idx, 1);
	if (activeShellId === id) {
		const neighbour = sessions[idx] ?? sessions[idx - 1] ?? null;
		activeShellId = neighbour?.id ?? null;
	}
}

/**
 * A new Shell tab with its assistant open and `text` typed into the box, not
 * sent: the user gets to `ssh` somewhere, choose Full access and read it first.
 */
export function openShellWithDraft(text: string): ShellSession {
	const session = createShellSession();
	session.sidebarOpen = true;
	session.composerSeed = text;
	setActiveTab('shell');
	return session;
}

/** Ensure at least one session exists, returning the active one. */
export function ensureShellSession(): ShellSession {
	const existing = getActiveShellSession();
	if (existing) return existing;
	if (sessions.length > 0) {
		activeShellId = sessions[0].id;
		return sessions[0];
	}
	return createShellSession();
}
