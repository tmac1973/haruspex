/**
 * Typed wrappers over the `code_session_*` commands (`db/code_sessions.rs`).
 *
 * They throw on failure rather than logging and returning a fallback: a
 * session store has to tell "no sessions" from "the save did not happen",
 * since the thread is written after every turn to survive a power cut.
 *
 * The translations done here are the backend, the helper list and the
 * session's helper settings: Rust stores them as opaque JSON, callers deal in
 * `BackendOverride`, a list of ids and an object keyed by helper id. The thread stays a string; it is
 * `#lib/code/session.ts`'s to encode and decode.
 */
import { invoke } from '@tauri-apps/api/core';
import { rpc } from '#lib/ipc/rpc.ts';
import type { CodeSessionMetaPatch as WireCodeSessionMetaPatch } from '#lib/ipc/gen/CodeSessionMetaPatch.ts';
import type { BackendOverride } from '#lib/api.ts';
import type { CodeSessionRow } from '#lib/ipc/gen/CodeSessionRow.ts';
import type { CodeSessionSaved } from '#lib/ipc/gen/CodeSessionSaved.ts';
import type { CodeSessionSummary } from '#lib/ipc/gen/CodeSessionSummary.ts';
import type { CodeForkMode } from '#lib/ipc/gen/CodeForkMode.ts';
import type { CodeLocation } from '#lib/ipc/gen/CodeLocation.ts';
import type { CodeProjectMade } from '#lib/ipc/gen/CodeProjectMade.ts';

export type { CodeSessionSummary, CodeLocation };

/**
 * A session's own helper settings, keyed by helper id. A helper absent from it
 * follows Settings → Code → Helpers; each helper parses its own entry.
 */
export type SessionHelperConfig = Record<string, unknown>;

/** A session row with its backend, helpers, helper settings and MCP servers decoded. */
export type CodeSessionRecord = Omit<
	CodeSessionRow,
	'backend' | 'helpers' | 'helper_config' | 'mcp_servers'
> & {
	backend: BackendOverride | null;
	/** The helper ids it offers; null: the ones on in Settings → Code → Helpers. */
	helpers: string[] | null;
	/** Its own helper settings; null: Settings → Code → Helpers for every helper. */
	helperConfig: SessionHelperConfig | null;
	/** The MCP server ids it offers; null: the servers with Code enabled in Settings → MCP servers. */
	mcpServers: string[] | null;
};

/**
 * Header fields to change. Absent leaves a field alone; `null` puts the
 * backend or effort back to the global setting.
 */
export interface CodeSessionMetaPatch {
	title?: string;
	backend?: BackendOverride | null;
	effort?: string | null;
	/** Null puts the session back on the helpers switched on in Settings. */
	helpers?: string[] | null;
	/** Null puts every helper back on its settings in Settings → Code → Helpers. */
	helperConfig?: SessionHelperConfig | null;
	/** Null puts the session back on the Code defaults in Settings → MCP servers. */
	mcpServers?: string[] | null;
	/** Whether its file tools reach outside its folder; null: Settings → Code. */
	outsideFolder?: boolean | null;
}

/** A stored backend that no longer parses falls back to the global one. */
function decodeBackend(json: string | null): BackendOverride | null {
	if (!json) return null;
	try {
		const parsed: unknown = JSON.parse(json);
		return parsed && typeof parsed === 'object' ? (parsed as BackendOverride) : null;
	} catch {
		return null;
	}
}

/** A stored id list that no longer parses falls back to the defaults. */
function decodeIds(json: string | null | undefined, what: string): string[] | null {
	if (!json) return null;
	try {
		const parsed: unknown = JSON.parse(json);
		if (Array.isArray(parsed) && parsed.every((id) => typeof id === 'string')) return parsed;
	} catch {
		// Falls through to the warning.
	}
	console.warn(`A Code session has a ${what} list that does not parse; using the defaults.`);
	return null;
}

/** Stored helper settings that no longer parse fall back to Settings. */
function decodeHelperConfig(json: string | null | undefined): SessionHelperConfig | null {
	if (!json) return null;
	try {
		const parsed: unknown = JSON.parse(json);
		if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
			return parsed as SessionHelperConfig;
		}
	} catch {
		// Falls through to the warning.
	}
	console.warn('A Code session has helper settings that do not parse; using Settings.');
	return null;
}

function toRecord(row: CodeSessionRow): CodeSessionRecord {
	const { helper_config, mcp_servers, ...rest } = row;
	return {
		...rest,
		backend: decodeBackend(row.backend),
		helpers: decodeIds(row.helpers, 'helper'),
		helperConfig: decodeHelperConfig(helper_config),
		mcpServers: decodeIds(mcp_servers, 'MCP server')
	};
}

/** Summaries for the sidebar, newest first. Never includes threads. */
export function listCodeSessions(): Promise<CodeSessionSummary[]> {
	return rpc.code_session_list();
}

/**
 * A new, empty session at `root`, which must be an existing folder. On
 * Windows `wslDistro` is the distro a Linux `root` is in (a
 * `\\wsl.localhost\…` root names its own; a native folder is refused).
 * With `worktree` the session works in a new git worktree of `root`'s
 * repository, on a new branch, as a worktree fork does.
 */
export async function createCodeSession(
	root: string,
	opts: {
		backend?: BackendOverride | null;
		effort?: string | null;
		wslDistro?: string | null;
		worktree?: boolean;
	} = {}
): Promise<CodeSessionRecord> {
	const row = await rpc.code_session_create({
		root,
		wslDistro: opts.wslDistro ?? null,
		backend: opts.backend ? JSON.stringify(opts.backend) : null,
		effort: opts.effort ?? null,
		worktree: opts.worktree ?? false
	});
	return toRecord(row);
}

/**
 * A new project: a folder called `name` in `parent`, with an empty git
 * repository. Throws when the name is taken or can't be a folder's.
 */
export function createCodeProject(parent: CodeLocation, name: string): Promise<CodeProjectMade> {
	return rpc.code_project_create({ parent: parent.root, wslDistro: parent.wslDistro, name });
}

export async function loadCodeSession(id: string): Promise<CodeSessionRecord> {
	return toRecord(await rpc.code_session_load({ id }));
}

/**
 * What a turn told the session's agent, saved with its thread so a restart
 * neither repeats it nor loses what came since: other sessions' file changes
 * up to `noticesSeenAt` (ms), and the branch it last knew (`undefined`: never
 * told, `null`: told there is none).
 */
export interface CodeSessionSeen {
	noticesSeenAt: number;
	agentBranch: string | null | undefined;
}

/** The stored `agent_branch` (`null` never told, `''` no branch) as `CodeSessionSeen` has it. */
export function decodeAgentBranch(stored: string | null | undefined): string | null | undefined {
	if (stored === null || stored === undefined) return undefined;
	return stored === '' ? null : stored;
}

function encodeAgentBranch(branch: string | null | undefined): string | null {
	if (branch === undefined) return null;
	return branch ?? '';
}

/**
 * Write the thread after a turn; pass `title` when the turn named the session,
 * and `seen` for what the turn told the agent. With `base`, the version the
 * thread is based on, it is written only while that is still the stored one.
 */
export function saveCodeSession(
	id: string,
	thread: string,
	title?: string,
	seen?: CodeSessionSeen,
	base?: number
): Promise<CodeSessionSaved> {
	return rpc.code_session_save({
		id,
		thread,
		title: title ?? null,
		noticesSeenAt: seen?.noticesSeenAt ?? null,
		agentBranch: seen ? encodeAgentBranch(seen.agentBranch) : null,
		base: base ?? null
	});
}

/**
 * Point a session whose folder is gone at `root`, an existing folder (in
 * `wslDistro`, as `createCodeSession` takes it). Returns the row as saved
 * (the root canonical).
 */
export async function setCodeSessionRoot(
	id: string,
	root: string,
	wslDistro: string | null = null
): Promise<CodeSessionRecord> {
	return toRecord(await rpc.code_session_set_root({ id, root, wslDistro }));
}

/**
 * Whether `path` is an existing folder, on the host or inside `wslDistro`.
 * True when the check itself fails.
 */
export async function folderExists(
	path: string,
	wslDistro: string | null = null
): Promise<boolean> {
	try {
		return (await invoke<boolean | null>('code_folder_exists', { path, wslDistro })) !== false;
	} catch {
		return true;
	}
}

/** The installed WSL2 distros (Windows); empty elsewhere or on failure. */
export async function wslDistros(): Promise<string[]> {
	try {
		return (await invoke<string[] | null>('code_wsl_distros')) ?? [];
	} catch {
		return [];
	}
}

/**
 * The canonical form of a picked folder, without making a session: on
 * Windows the distro and its `realpath`. Throws why it can't be used.
 */
export function resolveCodeFolder(root: string, wslDistro: string | null): Promise<CodeLocation> {
	return invoke<CodeLocation>('code_resolve_folder', { path: root, wslDistro });
}

/** Rename, or change the session's backend or effort, without touching the thread. */
export function updateCodeSessionMeta(id: string, patch: CodeSessionMetaPatch): Promise<void> {
	const wire: WireCodeSessionMetaPatch = {};
	if (patch.title !== undefined) wire.title = patch.title;
	if (patch.backend !== undefined) {
		wire.backend = patch.backend === null ? null : JSON.stringify(patch.backend);
	}
	if (patch.effort !== undefined) wire.effort = patch.effort;
	if (patch.helpers !== undefined) {
		wire.helpers = patch.helpers === null ? null : JSON.stringify(patch.helpers);
	}
	if (patch.helperConfig !== undefined) {
		wire.helperConfig = patch.helperConfig === null ? null : JSON.stringify(patch.helperConfig);
	}
	if (patch.mcpServers !== undefined) {
		wire.mcpServers = patch.mcpServers === null ? null : JSON.stringify(patch.mcpServers);
	}
	if (patch.outsideFolder !== undefined) wire.outsideFolder = patch.outsideFolder;
	return rpc.code_session_update_meta({ id, patch: wire });
}

export function deleteCodeSession(id: string): Promise<void> {
	return rpc.code_session_delete({ id });
}

/**
 * A new session holding messages `[0, at)` of `id`: read-only in the same
 * folder, or writable in a new git worktree (made by Rust, beside the repo).
 */
export async function forkCodeSession(
	id: string,
	at: number,
	mode: CodeForkMode
): Promise<CodeSessionRecord> {
	return toRecord(await rpc.code_session_fork({ id, at, mode }));
}
