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

import { prepareTurnSkills, skillsPromptSection, type TurnSkills } from '#lib/skills/turn.ts';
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
import type { InferenceTicket } from '#lib/agent/inferenceQueue.svelte.ts';
import type {
	AgentStopReason,
	CheckpointDecision,
	CheckpointEvent,
	SearchStep,
	SteeringMessage
} from '#lib/agent/loop.ts';
import {
	CheckpointGate,
	registerSessionCheckpointHandler
} from '#lib/agent/loop/checkpointGate.ts';
import { markStepDone, markStepProgress, newRunningStep } from '#lib/agent/steps.ts';
import { describeContextManaged } from '#lib/agent/contextBudget.ts';
import { logDebug } from '#lib/debugLog.ts';
import { getSettings, shellTurnMaxIterations } from '#lib/stores/settings.ts';
import type { ShellSelection } from '#lib/ipc/gen/ShellSelection.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import { remapIndexedRecords } from '#lib/agent/compaction.ts';
import { compactCodeThread, compactionDue } from '#lib/code/compaction.ts';
import type { CodeCompaction } from '#lib/code/session.ts';
import {
	SHELL_SUMMARY_PROMPT,
	compactionAfterTrim,
	shellModelThread
} from '#lib/shell/compaction.ts';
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
import { isCoreCutoverActive } from '#lib/ipc/coreCutover.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { applyCoreToolStep, awaitCoreTurn } from '#lib/stores/chat/coreDriver.ts';
import { toTurnHistory } from '#lib/stores/coreHistory.ts';
import { startShellHostedTurn } from '#lib/shell/hostedTurn.ts';
import { runShellTurn } from '#lib/shell/runShellTurn.ts';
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
/** Rendered-thread bound: past this many entries, trim to the recent window. */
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
	ticket = $state<InferenceTicket | null>(null);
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
	/** Checkpoint steering delivered during the active turn (shown live until commit). */
	liveSteering = $state<SteeringMessage[]>([]);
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
	integrationMarkerCount = $state(0);
	integrationCompletedCommands = $state(0);
	/**
	 * Full access: the assistant can run commands in this terminal and edit
	 * files (the code toolset, with the shell prompt plus a short addendum).
	 * Off is Read-only: it reads and suggests. Per-session toggle in the
	 * sidebar header, seeded from Settings → Shell's default.
	 */
	fullAccess = $state(getSettings().shellFullAccessDefault);
	// Per-session reasoning override (the sidebar Think toggle), seeded from
	// the global Reasoning setting at construction.
	thinkingEnabled = $state(getSettings().thinkingEnabled);
	private abortController: AbortController | null = null;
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
		return JSON.stringify(this.messages);
	}

	/** Restore a chat thread handed off from another window. */
	hydrateChat(json: string | null): void {
		if (!json) return;
		try {
			this.messages = JSON.parse(json) as ChatMessage[];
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
			this.lastError = 'Shell session not ready yet.';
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
		skill?: SkillDoc
	): Promise<void> => {
		const trimmed = text.trim();
		if (!trimmed && images.length === 0) return;
		const pre = await this.prepareSubmit();
		if (!pre) return;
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

		await this.submitShell({
			body,
			sessionContext: session.context,
			currentCwd: live.currentCwd,
			recentHistory: live.recentHistory,
			nestedSession: live.nestedSession,
			images
		});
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
	 * Commit a completed turn to the thread. `added` is every message the agent
	 * loop appended this turn: assistant tool_calls + tool results, plus its
	 * own nudges. We keep those pairs (so the next turn — especially "continue"
	 * after the step cap — replays what this turn actually did instead of
	 * re-investigating from scratch) and drop
	 * the loop's synthetic recovery / "answer now" nudges, since the assistant
	 * prose supersedes them. The context-budget fitter stubs and drops these as
	 * the window fills, so the PAYLOAD stays bounded and tool pairs never
	 * orphan; `trimThreadIfNeeded` separately bounds the RENDERED thread.
	 */
	private recordAssistantTurn(
		added: ChatMessage[],
		result: { finalText: string; rawText: string; stopReason: AgentStopReason },
		lastCallStats: { durationMs: number; completionTokens: number } | null,
		turnStartedAt: number,
		steered?: ReadonlySet<ChatMessage>
	): void {
		const toolPairs = added.filter(
			(m) => m.role === 'tool' || (m.role === 'assistant' && m.tool_calls) || steered?.has(m)
		);
		const wroteAgentsMd = toolPairs.some((m) =>
			m.tool_calls?.some((c) => c.function?.name === 'write_agents_md')
		);
		if (wroteAgentsMd) void this.showWrittenAgentsMd();
		// `rawText`, not `finalText`: the renderer turns `<think>` blocks into the
		// collapsible reasoning UI (convertThinkingBlocks), which finalizeStreamText
		// now strips. Storing finalText here would silently drop reasoning display.
		const assistantMsg: ChatMessage = { role: 'assistant', content: result.rawText };
		// Steps/stats/stops are keyed by the prose message's final index, which
		// now sits after any spliced-in tool pairs.
		const assistantIndex = this.messages.length + toolPairs.length;
		this.messages = [...this.messages, ...toolPairs, assistantMsg];
		// Snapshot the live steps onto this assistant message so the thread
		// shows what tools ran for each turn after the live row clears.
		if (this.searchSteps.length > 0) {
			this.messageSteps = { ...this.messageSteps, [assistantIndex]: this.searchSteps };
		}
		const stats = computeMessageStats(lastCallStats, Date.now() - turnStartedAt);
		if (stats) {
			this.messageStats = { ...this.messageStats, [assistantIndex]: stats };
		}
		// Record when the system forced this turn to stop (turn-limit / degraded
		// output) so the sidebar can show why + offer Continue.
		if (result.stopReason !== 'complete') {
			this.messageStops = { ...this.messageStops, [assistantIndex]: result.stopReason };
		}
		this.trimThreadIfNeeded();
	}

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
		if (this.messages.length < THREAD_TRIM_AT) return;
		const proseIdxs = this.messages
			.map((m, i) => (m.role === 'user' || (m.role === 'assistant' && !m.tool_calls) ? i : -1))
			.filter((i) => i >= 0);
		if (proseIdxs.length <= THREAD_KEEP_PROSE) return;
		const cutIdx = proseIdxs[proseIdxs.length - THREAD_KEEP_PROSE];
		if (cutIdx <= 0) return;
		const kept = this.messages.slice(cutIdx);
		const note: ChatMessage = {
			role: 'system',
			content:
				`[Older shell-assistant history trimmed (${cutIdx} messages) to keep the UI ` +
				`responsive. The terminal scrollback still has the full session.]`
		};
		const newMessages: ChatMessage[] = [note, ...kept];
		// messageSteps / messageStats / messageStops are keyed by message INDEX —
		// remap them against the rewritten array or they render under the wrong
		// bubbles (the chat tab learned this the hard way).
		this.messageSteps = remapIndexedRecords(this.messages, newMessages, this.messageSteps);
		this.messageStats = remapIndexedRecords(this.messages, newMessages, this.messageStats);
		this.messageStops = remapIndexedRecords(this.messages, newMessages, this.messageStops);
		this.messageHistorySent = remapIndexedRecords(
			this.messages,
			newMessages,
			this.messageHistorySent
		);
		this.compaction = compactionAfterTrim(this.compaction, cutIdx);
		this.messages = newMessages;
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
	private async buildTurnMessages(payload: ShellSubmission): Promise<{
		messages: ChatMessage[];
		skills: TurnSkills | undefined;
		/** The same prompt over the thread as it stands now (after a compaction). */
		rebuild: () => ChatMessage[];
	}> {
		// Both modes take AGENTS.md from the repo the shell is in — "how do I run
		// the tests?" is a troubleshooting question too — and the first turn in a
		// repo with AGENTS.md or project skills asks to trust it. Project skills
		// mostly drive edits and commands, so only Full access lists them.
		const project = await shellProject(hostCwd(payload.currentCwd));
		this.agentsMd = project.agentsMd;
		this.projectRoot = project.root;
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
		const rebuild = () => {
			const view = shellModelThread(this.messages, this.compaction);
			const thread = notice ? withNotice(view, notice) : view;
			return mergeLeadingSystemMessages([systemPrompt, ...thread]);
		};
		return { messages: rebuild(), skills, rebuild };
	}

	/**
	 * Summarise the older turns when `prompt`, about to go out, is near the
	 * window's edge, and return it rebuilt over the summary. Null when it isn't
	 * due, or nothing was summarised: the turn then goes ahead on the prompt it
	 * has, and the per-request fit keeps that inside the window.
	 */
	private async compactIfDue(
		prompt: ChatMessage[],
		rebuild: () => ChatMessage[],
		contextSize: number,
		signal: AbortSignal
	): Promise<ChatMessage[] | null> {
		const descriptor = resolveBackendDescriptor();
		const last = this.lastUsage?.contextSize === contextSize ? this.lastUsage.promptTokens : 0;
		if (!compactionDue(prompt, contextSize, last, descriptor.calibrationKey)) return null;
		this.compacting = true;
		let next: CodeCompaction | null;
		try {
			next = await compactCodeThread({
				messages: this.messages,
				compaction: this.compaction,
				backend: null,
				contextSize,
				signal,
				prompt: SHELL_SUMMARY_PROMPT
			});
		} catch (e) {
			if (signal.aborted) throw e;
			logDebug('shell', 'compaction failed', { error: errMessage(e) });
			return null;
		} finally {
			this.compacting = false;
		}
		if (!next) return null;
		this.compaction = next;
		this.contextNotice = 'Earlier turns were summarised to make room.';
		return rebuild();
	}

	/**
	 * After a turn saved the repo's AGENTS.md (`/init`; the tool is named as a
	 * string, since importing its module registers tools, which a store must
	 * not). The badge shows what the turn started with, which didn't have the
	 * file, so read it again. Never the trust prompt: approving the file
	 * already trusted a repo nobody had asked about, and an earlier "no" stands.
	 */
	private async showWrittenAgentsMd(): Promise<void> {
		const live = await this.fetchLiveContext().catch(() => null);
		const project = await knownShellProject(hostCwd(live?.currentCwd ?? null));
		this.projectRoot = project.root;
		this.agentsMd = project.agentsMd;
	}

	/**
	 * Lower-level entry: append a user turn with the given body and run one
	 * agent iteration. The system prompt is rebuilt every call so the freshest
	 * session context lands in it.
	 */
	submitShell = async (payload: ShellSubmission): Promise<void> => {
		if (this.isSubmitting) return;
		this.lastError = null;

		this.sidebarOpen = true;
		this.isSubmitting = true;
		this.streamingContent = '';
		this.searchSteps = [];
		this.contextNotice = null;

		this.messages = [...this.messages, userMessage(payload)];
		if (payload.recentHistory.length) {
			this.messageHistorySent = {
				...this.messageHistorySent,
				[this.messages.length - 1]: payload.recentHistory
			};
		}

		const { messages: turnMessages, skills, rebuild } = await this.buildTurnMessages(payload);
		// What the loop appends to `turnMessages`. Not a slice of it from its
		// pre-turn length: the context fit drops old turns from its front.
		const added: ChatMessage[] = [];
		// eslint-disable-next-line svelte/prefer-svelte-reactivity
		const steered = new Set<ChatMessage>();

		this.abortController = new AbortController();
		const signal = this.abortController.signal;
		const contextSize = resolveBackendDescriptor().contextSize;

		// Tok/s timing: the agent loop emits per-call stats via onCallStats; the
		// final answer is the last call, so keep overwriting and read it back
		// once the turn completes.
		let lastCallStats: { durationMs: number; completionTokens: number } | null = null;
		// Wall clock for the footer's elapsed figure. Started before the turn
		// rather than inside the loop: a code-mode turn spends most of its time
		// in tool calls, which no single call's duration accounts for.
		const turnStartedAt = Date.now();

		try {
			if (isCoreCutoverActive()) {
				const sessionId = String(this.boundSessionId ?? `shell-${this.name}`);
				const history = toTurnHistory($state.snapshot(this.messages).slice(0, -1) as ChatMessage[]);
				const recentOutput = payload.recentHistory.length ? payload.recentHistory.join('\n') : null;
				const images = payload.images ?? [];
				const unregisterCheckpoint = registerSessionCheckpointHandler(
					sessionId,
					(event, withdrawn) => this.checkpointGate.prompt(event, signal, withdrawn)
				);
				const hosted = startShellHostedTurn({
					sessionId,
					messages: turnMessages,
					fullAccess: this.fullAccess,
					cwd: payload.currentCwd ?? null,
					ptyId: this.boundSessionId ?? null,
					name: () => this.name,
					images
				});
				try {
					const streamed = await awaitCoreTurn({
						sessionId,
						signal,
						startTurn: async () => {
							const ack = await rpc.shell_send_turn({
								req: {
									sessionId,
									content: payload.body,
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
										recentOutput,
										foregroundProcess: payload.nestedSession?.command ?? null
									},
									history,
									images: images.length > 0 ? images : null
								},
								desktop: hosted.desktop
							});
							return ack.turnId;
						},
						cancelTurn: () => rpc.shell_cancel_turn({ sessionId }),
						onDelta: (full) => (this.streamingContent = full),
						onToolStep: (step) => {
							this.searchSteps = applyCoreToolStep(this.searchSteps, step);
						},
						onUsage: (u) => {
							this.lastUsage = { promptTokens: u.promptTokens, contextSize };
						}
					});
					if (streamed) {
						const doneSteps = this.searchSteps.filter((st) => st.status === 'done');
						if (doneSteps.length > 0) {
							this.messageSteps = { ...this.messageSteps, [this.messages.length]: doneSteps };
						}
						this.messages = [...this.messages, { role: 'assistant', content: streamed }];
						this.searchSteps = [];
					}
				} finally {
					unregisterCheckpoint();
					hosted.end();
				}
				return;
			}
			const result = await runShellTurn({
				messages: turnMessages,
				contextSize,
				compactIfDue: () => this.compactIfDue(turnMessages, rebuild, contextSize, signal),
				onUsage: (usage) => (this.lastUsage = { promptTokens: usage.prompt_tokens, contextSize }),
				visionSupported: true,
				cwd: payload.currentCwd,
				sessionId: this.boundSessionId,
				name: () => this.name,
				// Full access is the registry's Shell code profile (codeMode with
				// shellMode): the same tools Code mode had.
				codeMode: this.fullAccess,
				skills,
				maxIterations: shellTurnMaxIterations(getSettings()),
				codeAutoApprove: getSettings().codeAutoApprove,
				thinkingEnabled: this.thinkingEnabled,
				// Full access is the "write me a whole file" path, so it gets the
				// file-write ceiling from Settings → Inference → Model defaults rather
				// than a hardcoded literal. The old 16384 could not be raised by any
				// setting, and was additionally gated on thinking being ON — so the
				// one case that most needs room, a heavy reasoner writing a whole
				// file, was capped below what the user had configured.
				//
				// Passed explicitly instead of via `expectsFileOutput` because that
				// flag also arms the file-write nudge, and `fileWritten` is only set
				// by fs_write_* tools. Full access legitimately writes files with a
				// shell heredoc, which would leave the nudge nagging about a file
				// that is already on disk.
				maxResponseTokens: this.fullAccess ? getSettings().maxResponseTokensFileWrite : undefined,
				signal,
				onTicket: (t) => (this.ticket = t),
				onAdmitted: () => (this.ticket = null),
				onRequeue: (t) => (this.ticket = t),
				onAssistantDelta: (full) => (this.streamingContent = full),
				onCallStats: (stats) => (lastCallStats = stats),
				// The notice is for the pre-send fit, which can drop turns; the
				// in-loop trim only stubs old tool results and happens often.
				onContextManaged: (info) => {
					if (info.kind === 'fit') this.contextNotice = describeContextManaged(info);
				},
				onMessageAdded: (m) => added.push(m),
				onCheckpoint: (event) => this.checkpointGate.prompt(event, signal),
				onSteering: (steers) => {
					for (const m of added.slice(-steers.length)) steered.add(m);
					this.liveSteering = [...this.liveSteering, ...steers];
				},
				onToolStart: (call) => {
					this.searchSteps = [...this.searchSteps, newRunningStep(call)];
				},
				onToolProgress: (call, status) => {
					this.searchSteps = markStepProgress(this.searchSteps, call, status);
				},
				onToolEnd: (call, result, thumbDataUrl, artifacts) => {
					this.searchSteps = markStepDone(this.searchSteps, call, result, thumbDataUrl, artifacts);
				}
			});
			this.recordAssistantTurn(added, result, lastCallStats, turnStartedAt, steered);
		} catch (e) {
			const msg = errMessage(e);
			if (msg.includes('Aborted')) {
				this.lastError = 'Cancelled.';
			} else {
				this.lastError = msg;
				logDebug('shell', 'submit failed', { error: msg });
			}
		} finally {
			this.checkpointGate.cancel();
			this.liveSteering = [];
			this.streamingContent = '';
			this.searchSteps = [];
			this.isSubmitting = false;
			this.ticket = null;
			this.abortController = null;
			// A watched background command may have finished while this turn ran;
			// deliver its notification now that we're idle (deferred so this turn
			// fully unwinds first).
			queueMicrotask(() => void this.tryFlushWatchNotifications());
		}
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
