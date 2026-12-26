/**
 * The shapes of the engine surface (plan/archive/remote-api/phase-02): the operations
 * a client sends, the session state it reads, and the events that keep a copy
 * of that state current. Plain JSON throughout — they cross Tauri IPC, and in
 * phase 3 HTTP and a WebSocket. Rust routes them without looking inside
 * (`src-tauri/src/engine/`), so this file is their only definition.
 */
import type { RowOp } from '#lib/ipc/gen/RowOp.ts';
import type { HomeEmailRequest } from '#lib/home/emailRequests.ts';
import type { HomeGitHubRequest } from '#lib/home/githubRequests.ts';
import type { ChatMessage } from '#lib/api.ts';
import type { SearchStep } from '#lib/agent/turnTypes.ts';
import type { FileDiff } from '#lib/code/diff.ts';
import type { BgProcess } from '#lib/ipc/gen/BgProcess.ts';
import type { BackgroundTask } from '#lib/ipc/gen/BackgroundTask.ts';
import type { CodeSessionStatus } from '#lib/stores/code.svelte.ts';
import type { UserAnswer } from '#lib/stores/userQuestion.svelte.ts';
import type { JobInput, JobType, Schedule } from '#lib/stores/jobs.svelte.ts';
import type { PendingQueueEntry, RunStatus, StepStatus } from '#lib/agent/jobs/runner.svelte.ts';

export type EngineOp =
	| { type: 'sessions.list' }
	| { type: 'session.get'; id: string }
	| { type: 'session.open'; id: string }
	/**
	 * `wslDistro`: on Windows, the WSL distro a Linux `root` is in (a
	 * `\\wsl.localhost\…` root names its own). See `wsl.distros`. `worktree`:
	 * work in a new git worktree of `root`'s repository.
	 */
	| {
			type: 'session.new';
			root: string;
			effort?: string | null;
			wslDistro?: string | null;
			worktree?: boolean;
	  }
	/** The WSL2 distros a session can be made in (Windows); empty elsewhere. */
	| { type: 'wsl.distros' }
	/**
	 * `images`: hashes from `/api/v1/upload` (or the app's image URLs). A
	 * `/name` at the start runs as the input box runs it: a skill goes with
	 * the message, and a built-in answers `{handled, note, id}` instead.
	 */
	| { type: 'session.send'; id: string; text: string; images?: string[] }
	| { type: 'session.stop'; id: string }
	/** `/compact`: summarise the older turns now, keeping what `instructions` names. */
	| { type: 'session.compact'; id: string; instructions?: string }
	| { type: 'session.cancelShellWait'; id: string }
	/** Send a fresh snapshot event: the client saw a gap in `seq`. */
	| { type: 'session.resync'; id: string }
	/** A file in the session's folder, read-only: what the web client's viewer shows. */
	| { type: 'session.readFile'; id: string; path: string }
	| { type: 'chats.list' }
	/** The chats whose messages match every word of `query` (as prefixes): their ids. */
	| { type: 'chats.search'; query: string }
	| { type: 'chat.get'; id: string }
	| { type: 'chat.new' }
	/** As `session.send`. */
	| { type: 'chat.send'; id: string; text: string; images?: string[] }
	| { type: 'chat.stop'; id: string }
	| { type: 'chat.continue'; id: string }
	/** Run the last turn again: after a failure, or after `chat.rewind` cut its answer. */
	| { type: 'chat.retry'; id: string }
	/** Keep the first `keep` messages and delete the rest (Edit and Retry). */
	| { type: 'chat.rewind'; id: string; keep: number }
	| { type: 'chat.resync'; id: string }
	/** Delete a chat, stopping its turn. */
	| { type: 'chat.delete'; id: string }
	| { type: 'chat.rename'; id: string; title: string }
	/** Off: incognito from here on, as the chat's memory toggle. */
	| { type: 'chat.memory'; id: string; enabled: boolean }
	/** A chat's working folder (the open one's without `id`); null clears it. */
	| { type: 'chat.folder'; id?: string; path: string | null }
	| SessionOp
	| ModelsOp
	| { type: 'prompts.list' }
	| { type: 'prompts.answer'; promptId: string; answer: PromptAnswer }
	| JobOp
	| ObserveOp
	| ServersOp
	/** Home's cards in order, each with what it shows (`HomeCardView`). Read-only. */
	| { type: 'home.cards' }
	| NotebookOp
	/**
	 * What the app is set to show, for a client that can't read the settings:
	 * `{ lean, home, notebooks }` — Settings → General → Lean mode, and
	 * whether the Home and Notebooks tabs are on.
	 */
	| { type: 'app.mode' }
	/** The settings, secrets blanked; `keys` picks top-level settings. */
	| { type: 'settings.get'; keys?: string[] }
	/** Lay `patch` over the settings: objects merge key by key, anything else is replaced. */
	| { type: 'settings.patch'; patch: Record<string, unknown> };

/**
 * A job as a client writes it: the columns `jobs.get` returns, less the ones
 * the app owns (ids, times, the schedule's columns, the inline API key).
 */
export type JobFields = Partial<
	Pick<
		JobInput,
		| 'name'
		| 'description'
		| 'working_dir'
		| 'job_type'
		| 'model_remote_base_url'
		| 'model_remote_api_key_id'
		| 'model_remote_model_id'
		| 'model_remote_context_size'
		| 'model_remote_vision_supported'
		| 'model_advanced'
	>
>;

/** A step as a client writes it: its prompt, or the prompt and deep research. */
export type JobStepWrite = string | { prompt: string; deep_research?: boolean };

/**
 * The Jobs tab (main window). `config` is the job type's own settings, laid
 * over its defaults (`jobs.types` lists them); `schedule` only for a type
 * that can be scheduled.
 */
export type JobOp =
	| { type: 'jobs.types' }
	| { type: 'jobs.list' }
	| { type: 'jobs.get'; jobId: number }
	| {
			type: 'jobs.create';
			job: JobFields & { name: string; job_type: JobType };
			steps?: JobStepWrite[];
			config?: Record<string, unknown>;
			schedule?: Schedule;
	  }
	/** Only what it names changes; `steps`, when given, replaces them all. */
	| {
			type: 'jobs.update';
			jobId: number;
			job?: JobFields;
			steps?: JobStepWrite[];
			config?: Record<string, unknown>;
			schedule?: Schedule;
	  }
	| { type: 'jobs.duplicate'; jobId: number }
	| { type: 'jobs.delete'; jobId: number }
	/** Run now, or queue behind the run in progress. `chained` is the run view's Resume. */
	| { type: 'jobs.run'; jobId: number; trigger?: 'manual' | 'chained' }
	/** Stop the run in progress, or take a queued one out of the queue. */
	| { type: 'run.cancel'; runId: number }
	| { type: 'runs.list'; jobId: number }
	| { type: 'runs.get'; runId: number }
	/**
	 * The run in view (in progress, or the last until another starts), every
	 * run going now as `active`, and the queue.
	 */
	| { type: 'runs.current' }
	| { type: 'runs.delete'; runId: number }
	/** Send a fresh `job-run` event for a run in progress: the client saw a gap in `seq`. */
	| { type: 'runs.resync'; runId: number };

/** A Code session's controls beyond sending, as the Code tab has them. */
export type SessionOp =
	/** Close its sub-tab: stop its turn and background processes. The session stays saved. */
	| { type: 'session.close'; id: string }
	/** Delete a saved session; a worktree it works in stays. */
	| { type: 'session.delete'; id: string }
	/**
	 * A new saved session from the message at `index` (one of yours, or an
	 * answer), not opened. `worktree` gives it a worktree of its own.
	 */
	| { type: 'session.fork'; id: string; index: number; mode?: 'readOnly' | 'worktree' }
	/**
	 * Cut an open, idle session back to the message at `index`, in place (Fork's
	 * cut). `restoreFiles` (default true) puts back what its write and edit
	 * tools changed since; a file changed after the agent wrote it is left
	 * unless `overwrite` names it. `dryRun` only says what it would do.
	 * Commands' changes are not undone.
	 */
	| {
			type: 'session.rewind';
			id: string;
			index: number;
			restoreFiles?: boolean;
			overwrite?: string[];
			dryRun?: boolean;
	  }
	| { type: 'session.rename'; id: string; title: string }
	/** From the next turn; null follows Settings. */
	| { type: 'session.effort'; id: string; effort: string | null }
	/** From the next turn; null follows Settings → Inference. */
	| { type: 'session.model'; id: string; model: SessionModel | null }
	/** One of `SessionMeta.background`, by its id. */
	| { type: 'session.stopBackground'; id: string; processId: string };

/** A session's own model: a server, a model on it, and a key by its id. */
export interface SessionModel {
	baseUrl: string;
	modelId?: string;
	apiKeyId?: string;
	contextSize?: number;
	visionSupported?: boolean;
}

/** The models a session can use. */
export type ModelsOp =
	/**
	 * What Settings → Inference has active (`settings`), the saved remote
	 * options (`profiles`), the saved servers (`servers`: `{ url, name,
	 * apiKeyId, models: [{ id, contextSize, vision }] }`, OpenRouter left
	 * out), and the API keys by name. Older apps send no `servers`.
	 */
	| { type: 'models.list' }
	/** A server's models, as the model picker's Load models finds them. */
	| { type: 'models.probe'; baseUrl: string; apiKeyId?: string };

/** Watching the app: its debug log, the inference queue, and the background tasks. */
export type ObserveOp =
	/**
	 * The debug log's lines after `since` (a `seq`; 0 for the newest), at
	 * most `lines` (default 200, at most 2000), holding `contains` if given.
	 * One window's log: `window`, or the main one. `next` reads on.
	 */
	| { type: 'debug.tail'; since?: number; lines?: number; contains?: string; window?: string }
	/** The inference queue's tickets: who holds a slot, who waits, on which lane. */
	| { type: 'inference.queue' }
	/** The background tasks, or one owner's (`chat:<id>`, `code:<id>`). */
	| { type: 'tasks.list'; owner?: string }
	/** One background task, as `tasks.list` shows it. */
	| { type: 'tasks.get'; taskId: string }
	| { type: 'tasks.cancel'; taskId: string };

/** The local model server and the bundled image engine. */
export type ServersOp =
	/** The local model server: Settings' mode, its status, its model, its last error. */
	| { type: 'inference.server' }
	/** Start Server in Settings → Inference: Local mode only. Answers once it's starting. */
	| { type: 'inference.start' }
	| { type: 'inference.stop' }
	/** Stop the bundled image engine, freeing its VRAM; a picture it is drawing fails. */
	| { type: 'imageEngine.stop' };

/** A background task changed: started, moved on, or ended. `seq` counts these alone. */
export type TaskEvent = { type: 'task'; seq: number; task: BackgroundTask };

/** A run's step as events carry it: no streaming text, reasoning or tool steps. */
export interface JobRunStepLive {
	index: number;
	/** The stage, for named-stage types; null for a prompt step. */
	description: string | null;
	promptAuthored: string;
	status: StepStatus;
	output: string;
	error: string | null;
	usage: { promptTokens: number; completionTokens: number } | null;
	/** How many tool calls it has made. `runs.get` has them. */
	toolCalls: number;
	startedAt: number | null;
	finishedAt: number | null;
}

/** The run in progress, as events carry it. */
export interface JobRunLive {
	id: number;
	jobId: number;
	jobName: string;
	jobType: JobType;
	status: RunStatus;
	error: string | null;
	currentStepIndex: number;
	waitingForSlot: boolean;
	startedAt: number;
	finishedAt: number | null;
	steps: JobRunStepLive[];
}

/**
 * What the Jobs tab's runner did. `job-run` when anything but the text
 * changes, `job-run-live` for the running step's text (coalesced), both with
 * `seq` per run; `job-queue` when the queue changes, with its own `seq`.
 */
export type JobEvent =
	| { type: 'job-run'; seq: number; runId: number; run: JobRunLive }
	| { type: 'job-run-live'; seq: number; runId: number; stepIndex: number; streaming: string }
	| { type: 'job-queue'; seq: number; queue: PendingQueueEntry[] };

/** A step as a client draws it: the diff card worked out, as `CodeSteps.svelte` does. */
export type StepState = SearchStep & { diff: FileDiff | null };

/** Everything about a session outside its thread that a client shows. */
export interface SessionMeta {
	title: string;
	usage: { promptTokens: number; completionTokens: number; contextSize: number } | null;
	lastError: string | null;
	saveError: string | null;
	folderMissing: boolean;
	/** Steering messages queued for the running turn's next step. */
	steering: string[];
	background: BgProcess[];
	/** The Shell tab an `open_in_shell` turn waits on. */
	shellWait: { shellName: string; command: string } | null;
	/**
	 * The summary standing in for the older turns (`code/compaction.ts`): the
	 * agent works from it and `messages[at…]`, and every message still shows.
	 */
	compaction: { at: number; summary: string } | null;
	/** Older turns are being summarised, before a turn or for `/compact`. */
	compacting: boolean;
}

/** A session as a client holds it. `session.get` returns it; events keep it current. */
export interface SessionState extends SessionMeta {
	id: string;
	root: string;
	/** The WSL distro `root` is in (Windows), or null for a folder on the host. */
	wslDistro: string | null;
	status: CodeSessionStatus;
	busy: boolean;
	/** The answer being written. */
	streamingContent: string;
	/** The tool round in flight: reasoning, then text. */
	roundText: string;
	/** Steps of the turn in flight. */
	searchSteps: StepState[];
	messages: ChatMessage[];
	/** Steps of finished turns, by the index of the answer that ends them. */
	messageSteps: Record<number, StepState[]>;
	messageStats: Record<number, unknown>;
	messageStops: Record<number, unknown>;
}

/** One row of `sessions.list`. `status` is null for a session no window has open. */
export interface SessionListItem {
	id: string;
	title: string;
	root: string;
	/** See `SessionState.wslDistro`. */
	wslDistro: string | null;
	status: CodeSessionStatus | null;
	/** The window that has it open, or null. */
	window: string | null;
	/**
	 * When it was last saved (ms), or null for one never saved or listed by
	 * a detached window. Missing from a Haruspex older than plan/archive/instance-sync.
	 */
	updatedAt?: number | null;
}

export type PromptKind =
	| 'command'
	| 'question'
	| 'sandbox'
	| 'memory'
	| 'mcp'
	| 'skill'
	| 'repo-trust'
	| 'screen-capture'
	| 'camera'
	| 'file-conflict';

/** Something a turn is waiting on a person for. */
export interface Prompt {
	/** `<window label>:<n>`; answers must name it, so a stale answer can't hit the next prompt. */
	promptId: string;
	kind: PromptKind;
	/**
	 * The session that asked, by core's id, when known. A question names only a
	 * Code session here, and any other in `chatId`.
	 */
	sessionId: string | null;
	/** The chat, Shell tab or notebook chat that asked, likewise. */
	chatId?: string | null;
	/** The job run that asked (guided planning's reviews, an asset job's style anchor). */
	runId?: number | null;
	/** Whether a client can answer it; every kind can now, so a new kind starts false. */
	answerable: boolean;
	/** Who is asking, as the modal says it. */
	requester: string | null;
	/** What the modal shows: the command, the question and its options, the tool. */
	detail: Record<string, unknown>;
}

export type PromptAnswer =
	| { kind: 'command'; choice: 'allow_once' | 'allow_session' | 'deny' }
	| { kind: 'question'; answer: UserAnswer }
	| { kind: 'sandbox'; choice: 'allow_once' | 'allow_chat' | 'deny' }
	| { kind: 'memory'; choice: 'allow_once' | 'allow_session' | 'deny' }
	| { kind: 'mcp'; choice: 'allow_once' | 'allow_always' | 'deny' }
	/** Save the file as shown, or as `text` when it was edited first; or reject it, saying why. */
	| { kind: 'skill'; action: 'save'; text?: string }
	| { kind: 'skill'; action: 'reject'; reason: string }
	| { kind: 'repo-trust'; trust: boolean }
	| { kind: 'screen-capture'; choice: 'allow' | 'deny' }
	| { kind: 'camera'; choice: 'allow' | 'deny' }
	/** Replace the file, save under a free name next to it (`counter`), or don't write. */
	| { kind: 'file-conflict'; choice: 'overwrite' | 'counter' | 'cancel' };

/**
 * What a session did. `seq` counts per session, so a client that sees a gap
 * knows it missed something and asks for a snapshot rather than guessing.
 */
export type SessionEvent = { seq: number; sessionId: string } & (
	| { type: 'snapshot'; state: SessionState }
	| { type: 'status'; status: CodeSessionStatus; busy: boolean }
	| { type: 'live'; streamingContent: string; roundText: string }
	| { type: 'steps'; searchSteps: StepState[] }
	| { type: 'meta'; meta: SessionMeta }
	| { type: 'closed' }
);

/** A window's prompts changed. `seq` counts per window. */
export type PromptEvent = { seq: number; sessionId: string | null } & (
	{ type: 'prompt'; prompt: Prompt } | { type: 'prompt-cleared'; promptId: string }
);

/** One row of `chats.list`. */
export interface ChatListItem {
	id: string;
	title: string;
	updatedAt: number;
	/** The chat open on the desktop. */
	open: boolean;
	/** A turn is running, or a send waits for the model. A send to it steers the turn. */
	busy: boolean;
	/** Waiting: for the model to start, or for another turn to finish. */
	waiting: boolean;
	/** It finished an answer nobody has looked at yet. */
	unread: boolean;
}

/**
 * A chat as a client holds it. Turn fields are live for a chat that is open
 * on the desktop or has a turn running; any other is its saved thread.
 */
export interface ChatState {
	id: string;
	title: string;
	messages: ChatMessage[];
	messageSteps: Record<number, SearchStep[]>;
	messageStats: Record<number, unknown>;
	messageStops: Record<number, unknown>;
	open: boolean;
	busy: boolean;
	waitingForSlot: boolean;
	compacting: boolean;
	streamingContent: string;
	searchSteps: SearchStep[];
	error: string | null;
	lastTurnFailed: boolean;
	contextUsage: { promptTokens: number; completionTokens: number } | null;
	workingDir: string | null;
	memoryEnabled: boolean;
}

/**
 * What a chat did: a whole snapshot, or a patch of the fields that changed.
 * `seq` counts per chat, as for sessions.
 */
export type ChatEvent = { seq: number; chatId: string } & (
	{ type: 'chat-snapshot'; state: ChatState } | { type: 'chat-update'; patch: Partial<ChatState> }
);

/**
 * A Home card was added, removed, moved, resized or given a new fetched
 * result. A new run of a card's job sends `job-run`, not this. `seq` counts
 * these alone.
 */
export type HomeEvent = { type: 'home-card'; seq: number; cardId: string };

/**
 * The notebooks (the Notebooks tab), for a client: read, search and edit
 * text, table and checklist cards, rename, pin or trash a notebook, and use
 * a notebook's own chat. Answered
 * by the main window. Card and row payloads are the desktop's own
 * (`NotebookDetail`, `NotebookCard`); a stale `expectedVersion` fails with
 * "conflict". No field is called `id`: that routes an op to a session.
 */
export type NotebookOp =
	| { type: 'notebooks.list' }
	| { type: 'notebooks.get'; notebookId: string }
	| { type: 'notebooks.rows'; cardId: string; offset: number; limit: number }
	| { type: 'notebooks.search'; query: string }
	| { type: 'notebooks.create'; title: string }
	| { type: 'notebooks.rename'; notebookId: string; title: string }
	| { type: 'notebooks.pin'; notebookId: string; pinned: boolean }
	/** Moves it to Trash there; it is restored there. */
	| { type: 'notebooks.trash'; notebookId: string }
	| {
			type: 'notebooks.card.add';
			notebookId: string;
			kind: 'text' | 'table' | 'checklist';
			title?: string;
			body?: string;
			after?: string | null;
	  }
	| {
			type: 'notebooks.card.update';
			cardId: string;
			expectedVersion: number;
			title?: string;
			body?: string;
	  }
	| { type: 'notebooks.rows.apply'; cardId: string; expectedVersion: number; ops: RowOp[] }
	| { type: 'notebooks.card.delete'; cardId: string }
	| { type: 'notebooks.card.history'; cardId: string }
	| { type: 'notebooks.card.rollback'; cardId: string; revisionId: number }
	| { type: 'notebooks.chat.get'; notebookId: string }
	| { type: 'notebooks.chat.send'; notebookId: string; text: string }
	| { type: 'notebooks.chat.stop'; notebookId: string };

/** A notebook (or its chat) changed: a client reads it again. */
export type NotebookEvent =
	| { type: 'notebook-changed'; seq: number; notebookId: string }
	| { type: 'notebook-chat'; seq: number; notebookId: string };

/** `notebooks.chat.get`'s answer. */
export interface NotebookChatView {
	messages: { role: 'user' | 'assistant'; content: string }[];
	busy: boolean;
	streaming: string;
	step: string | null;
	error: string | null;
}

/** A run as a Home card names it. */
export interface HomeRunLine {
	jobName: string;
	/** "Done", "Failed", … */
	status: string;
	/** When it finished, or started; null for a queued run. */
	at: number | null;
}

/** What a judged or pinned card's job is doing now. */
export interface HomeJobState {
	running: boolean;
	/** Running, but waiting for chat or the model. */
	waiting: boolean;
	queued: boolean;
	/** The latest run's error, when it failed. */
	failed: string | null;
	/** When the shown result was made. */
	updatedAt: number | null;
}

export interface HomeEmailItem {
	from: string;
	subject: string;
	date: string;
	why: string;
}

export interface HomeNewsItem {
	title: string;
	link: string;
	source: string;
	published: number | null;
	summary: string;
}

export interface HomeMeetingGroup {
	/** "Now", "Later today", … as of when the card was read. */
	name: string;
	events: {
		summary: string;
		time: string;
		location: string | null;
		joinUrl: string | null;
		/** RFC 3339, for working out which meeting is next. */
		start: string;
		end: string;
		allDay: boolean;
	}[];
}

/** What one card shows, by its type: render-ready, so a client needs no other call. */
export type HomeCardPayload =
	| {
			type: 'jobs';
			/** The runs going now, oldest first, each as a line ("Step 2 of 4 · Plan"). */
			runs: {
				jobName: string;
				line: string;
				/** The run's status: `running`, or `needs_input` while it waits on an answer. */
				status: string;
				/** How far it is, 0 to 1; null with nothing to measure. */
				progress: number | null;
			}[];
			queued: number;
			recent: HomeRunLine[];
	  }
	/** Built by the client from `sessions.list` and `prompts.list`. */
	| { type: 'code_sessions' }
	| (HomeJobState & {
			type: 'pinned_job';
			/** False once the job was deleted. */
			exists: boolean;
			/** The latest successful run's output, markdown, cut to 4 KB. */
			output: string | null;
			truncated: boolean;
	  })
	/** `items` is null before the first successful run. */
	| (HomeJobState & {
			type: 'important_emails';
			/** The addresses of the accounts the job reads; null when none is left. */
			accounts: string | null;
			items: HomeEmailItem[] | null;
	  })
	| (HomeJobState & { type: 'news'; items: HomeNewsItem[] | null })
	| (HomeJobState & {
			type: 'email_requests';
			/** "Email me@x.com with “ask haruspex” in the subject."; null until the job is read. */
			setup: string | null;
			/** Newest first; null when they couldn't be read. */
			requests: HomeEmailRequest[] | null;
	  })
	| (HomeJobState & {
			type: 'github_requests';
			/** "Comment /haruspex investigate on an issue in o/r."; null until the job is read. */
			setup: string | null;
			/** Newest first; null when they couldn't be read. */
			requests: HomeGitHubRequest[] | null;
	  })
	| {
			type: 'upcoming_meetings';
			/** Null before the first read. */
			groups: HomeMeetingGroup[] | null;
			problems: string[];
			/** Why the last read failed; the last good result still shows. */
			error: string | null;
			updatedAt: number | null;
	  }
	| {
			type: 'weather';
			place: string;
			/** Null before the first read. */
			now: { temp: string; label: string; icon: string; wind: string } | null;
			today: string | null;
			tomorrow: string | null;
			error: string | null;
			updatedAt: number | null;
	  }
	| {
			type: 'github';
			/** Who it covers: owners and repos, or "My repos". */
			scope: string;
			/** Null before the first read. */
			items: HomeGitHubItem[] | null;
			/** What an empty list says, by preset. */
			empty: string;
			/** Why it can't read GitHub now ("Start GitHub in …"); the last result still shows. */
			notice: string | null;
			error: string | null;
			updatedAt: number | null;
	  }
	/** A card type this app doesn't know: its title only. */
	| { type: 'unknown' };

export interface HomeGitHubItem {
	repo: string;
	number: number;
	title: string;
	url: string;
	author: string;
	labels: string[];
	comments: number;
	updatedAt: string;
	isPr: boolean;
}

/** One row of `home.cards`. */
export interface HomeCardView {
	id: string;
	size: 'normal' | 'wide';
	title: string;
	payload: HomeCardPayload;
}

export type EngineEvent = (
	SessionEvent | PromptEvent | ChatEvent | JobEvent | TaskEvent | HomeEvent | NotebookEvent
) & {
	/** Stamped by Rust: the window the event came from. */
	window?: string;
};

const SESSION_EVENTS = new Set(['snapshot', 'status', 'live', 'steps', 'meta', 'closed']);

export function isSessionEvent(e: EngineEvent): e is SessionEvent & { window?: string } {
	return SESSION_EVENTS.has(e.type);
}

export function isChatEvent(e: EngineEvent): e is ChatEvent & { window?: string } {
	return e.type === 'chat-snapshot' || e.type === 'chat-update';
}

const JOB_EVENTS = new Set(['job-run', 'job-run-live', 'job-queue']);

export function isJobEvent(e: EngineEvent): e is JobEvent & { window?: string } {
	return JOB_EVENTS.has(e.type);
}

export function isTaskEvent(e: EngineEvent): e is TaskEvent & { window?: string } {
	return e.type === 'task';
}

export function isHomeEvent(e: EngineEvent): e is HomeEvent & { window?: string } {
	return e.type === 'home-card';
}

export function isNotebookEvent(e: EngineEvent): e is NotebookEvent & { window?: string } {
	return e.type === 'notebook-changed' || e.type === 'notebook-chat';
}

/** `session.readFile`'s answer. */
export interface FileContent {
	/** Relative to the session's folder. */
	path: string;
	content: string;
	/** Cut at `MAX_FILE_CHARS`; the rest is on the computer. */
	truncated: boolean;
}
