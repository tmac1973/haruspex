/**
 * What the Code pane shows of a session and asks of it, whoever runs it: a
 * `CodeSession` here, or a session on another computer seen through its
 * Remote control (plan/archive/instance-sync/). Each type is the local session's,
 * so the two can't drift.
 *
 * `capabilities` says which controls apply. A component hides a control
 * whose capability is off rather than disabling it; a local session has
 * them all in the window, and nearly all in a browser.
 */
import type { CodeFolderListing } from '#lib/ipc/gen/CodeFolderListing.ts';
import type { CodeForkMode } from '#lib/ipc/gen/CodeForkMode.ts';
import type { CodeSession } from '#lib/stores/code.svelte.ts';

type S = CodeSession;

export interface CodeSessionCapabilities {
	/** The branch control, and git state in the transcript. */
	git: boolean;
	/** Settings → Code → Helpers for this session. */
	helpers: boolean;
	/** Moving it into a window of its own. */
	detachWindow: boolean;
	/** Opening its folder in a Shell tab here. */
	openInShell: boolean;
	/** Opening its files in this computer's editor. */
	openInEditor: boolean;
	/** Showing its web pages in a preview window on this computer. */
	previewWindow: boolean;
	/** Its folder is on this computer: folder pickers, file actions, dropped paths. */
	localFiles: boolean;
	/** The pull request badge: watched by the computer it runs on. */
	prs: boolean;
	/** Where its project deploys, and publishing it: from the computer it runs on. */
	deploy: boolean;
}

/** A local session's: everything. */
export const ALL_CAPABILITIES: Readonly<CodeSessionCapabilities> = Object.freeze({
	git: true,
	helpers: true,
	detachWindow: true,
	openInShell: true,
	openInEditor: true,
	previewWindow: true,
	localFiles: true,
	prs: true,
	deploy: true
});

/**
 * A browser's own session: it runs on the computer that serves the page, so
 * its files open in the read-only viewer (`readFile`), its folder in a list
 * of its own (`files`), and a browser has no windows to move it to.
 */
export const BROWSER_CAPABILITIES: Readonly<CodeSessionCapabilities> = Object.freeze({
	...ALL_CAPABILITIES,
	detachWindow: false,
	openInEditor: false
});

export interface CodeSessionView {
	readonly capabilities: CodeSessionCapabilities;

	readonly id: S['id'];
	readonly title: S['title'];
	readonly root: S['root'];
	readonly wslDistro: S['wslDistro'];
	readonly status: S['status'];
	readonly busy: S['busy'];
	readonly readOnly: S['readOnly'];
	readonly projectRoot: S['projectRoot'];
	readonly messages: S['messages'];
	readonly messageSteps: S['messageSteps'];
	readonly messageStats: S['messageStats'];
	readonly messageStops: S['messageStops'];
	readonly searchSteps: S['searchSteps'];
	readonly streamingContent: S['streamingContent'];
	readonly roundText: S['roundText'];
	readonly steering: S['steering'];
	readonly steeringSent: S['steeringSent'];
	readonly steeringDelivered: S['steeringDelivered'];
	readonly returnedSteering: S['returnedSteering'];
	readonly returnedImages: S['returnedImages'];
	readonly prefill: S['prefill'];
	readonly pendingToolCalls: S['pendingToolCalls'];
	readonly lastError: S['lastError'];
	readonly saveError: S['saveError'];
	readonly folderMissing: S['folderMissing'];
	readonly compaction: S['compaction'];
	readonly compacting: S['compacting'];
	readonly contextNotice: S['contextNotice'];
	readonly usage: S['usage'];
	readonly totals: S['totals'];
	readonly background: S['background'];
	readonly shellWait: S['shellWait'];
	readonly effort: S['effort'];
	readonly backend: S['backend'];
	readonly fileNotes: S['fileNotes'];
	readonly ticket: S['ticket'];
	readonly pauseCheckpoint: S['pauseCheckpoint'];

	send: S['send'];
	stop: S['stop'];
	resolveCheckpoint: S['resolveCheckpoint'];
	continueTurn: S['continueTurn'];
	compactNow: S['compactNow'];
	cancelShellWait: S['cancelShellWait'];
	setEffort: S['setEffort'];
	setBackend: S['setBackend'];
	takePrefill: S['takePrefill'];
	takeReturnedSteering: S['takeReturnedSteering'];
	takeReturnedImages: S['takeReturnedImages'];
	setDraftReader: S['setDraftReader'];
	refreshBackground: S['refreshBackground'];
	stopBackground?: S['stopBackground'];
	/** Stop a running subtask, by its card's id. */
	stopSubtask?: S['stopSubtask'];
	checkFolder: S['checkFolder'];
	/** Take back a steering message that hasn't been delivered yet. */
	removeSteering: S['removeSteering'];

	// Only some capabilities need these.
	readonly git?: S['git'];
	readonly pr?: S['pr'];
	readonly deploy?: S['deploy'];
	/** Put text in the message box, after what is there. Nothing is sent. */
	addToDraft?: S['addToDraft'];
	refreshGit?: S['refreshGit'];
	readonly helpers?: S['helpers'];
	setSessionHelpers?: S['setSessionHelpers'];
	readonly helperConfig?: S['helperConfig'];
	setSessionHelperConfig?: S['setSessionHelperConfig'];
	readonly mcpServers?: S['mcpServers'];
	setSessionMcpServers?: S['setSessionMcpServers'];
	/** Whether its file tools reach outside its folder; null: Settings → Code. */
	readonly outsideFolder?: S['outsideFolder'];
	setOutsideFolder?: S['setOutsideFolder'];
	readonly agentsMd?: S['agentsMd'];
	/** Stop reading the project's AGENTS.md (the owner untrusted it). */
	ignoreProject?: S['ignoreProject'];
	moveTo?: S['moveTo'];
	goToShell?: S['goToShell'];
	/** Fork from message `index`, opening the fork; a local session's is `forkFromMessage`. */
	fork?: (index: number, mode: CodeForkMode) => Promise<void>;
	/** What Rewind to here at message `index` would cut to and put back. */
	planRewind?: S['planRewind'];
	/** Rewind to here: cut the thread back in place, putting files back. */
	rewind?: S['rewind'];
	/** `/new`: a new session in the same folder, opened beside this one. */
	newBeside?: () => Promise<void>;
	/** Close its tab here. A local session closes through `closeSession`. */
	close?: () => Promise<void>;

	// Another computer's session (plan/archive/instance-sync/).
	/** The computer it runs on; absent for a session running here. */
	readonly peer?: { id: string; name: string };
	/** Why nothing can be sent now (that computer is offline), or null. */
	readonly blockedReason?: string | null;
	/** Notes its `/name` commands answered with, as the pane's own are kept. */
	readonly notes?: { text: string; at: number }[];
	/** Read a file in its folder, for the read-only viewer. */
	readFile?: (path: string) => Promise<{ content: string; truncated: boolean } | undefined>;
	/** Its folder in a browser (`SessionFilesModal`), which has no file manager. */
	readonly files?: SessionFiles;
}

/** Paths are from the session's folder; empty is that folder. */
export interface SessionFiles {
	list(path: string, showHidden: boolean): Promise<CodeFolderListing>;
	/** Where a file downloads from, or a folder as a zip. */
	downloadUrl(path: string): string;
}
