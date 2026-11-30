/**
 * Tool-shared helpers — used by web.ts, email.ts, fs-write.ts, and the
 * various read tools. Keeping these here lets individual tool modules
 * stay focused on their own schemas and prompts, while the boilerplate
 * (sub-agent sampling params, proxy_fetch payload shape, error
 * formatting, displayLabel accessor) lives in one place.
 */

import { invoke } from '@tauri-apps/api/core';
import { ioRoot, relativeToRoot } from '#lib/code/paths.ts';
import { delegateHolding, heldFileRefusal } from '#lib/helpers/three/delegateHolds.ts';
import type { ShellSelection } from '#lib/ipc/gen/ShellSelection.ts';
import { chatCompletion, type BackendOverride, type ChatMessage } from '#lib/api.ts';
import {
	getChatTemplateKwargs,
	getSamplingParams,
	getSettings,
	getSearchProxy
} from '#lib/stores/settings.ts';
import type { FetchedPage } from '#lib/ipc/gen/FetchedPage.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import { errMessage } from '#lib/utils/error.ts';
import { stripThinkBlocks } from '#lib/markdown.ts';
import { toolError, type ToolContext } from '#lib/agent/tools/types.ts';
import type { SaveTarget } from '#lib/agent/tools/_saveGenerated.ts';

/**
 * Build a `displayLabel` function that pulls one named arg as a string.
 * Used by ~80% of tools whose label is just `(args) => (args.path as string) || ''`.
 */
export const labelArg =
	(key: string) =>
	(args: Record<string, unknown>): string =>
		(args[key] as string) ?? '';

// Re-exported from a module of their own, which imports nothing: the step
// UI (SearchStep) needs them, and importing this file pulls in the
// inference API, settings and more, which the web client's bundle can do
// without.
export {
	FETCH_FAILURE_PREFIXES,
	isFetchFailureResult,
	isToolErrorResult
} from '#lib/agent/tools/_toolResult.ts';

/**
 * Invoke args naming the WSL distro the Shell tab runs, so the `fs_*_absolute`
 * commands can reach an in-distro path (/home/…) through the distro's
 * `\\wsl.localhost\<distro>` share. Empty for PowerShell and on Linux/macOS.
 */
export function wslDistroArg(): { wslDistro?: string } {
	const sel = getSettings().shellSelection;
	return sel?.kind === 'wsl' ? { wslDistro: sel.distro } : {};
}

/**
 * `wslDistroArg` for a tool call: the Shell picker's distro for a Shell-tab
 * turn, the session's own (`ctx.wslDistro`) for a Code-tab one, which must
 * never follow what the Shell tab last chose.
 */
export function ctxWslDistroArg(ctx: { shellMode?: boolean; wslDistro?: string | null }): {
	wslDistro?: string;
} {
	if (ctx.shellMode) return wslDistroArg();
	return ctx.wslDistro ? { wslDistro: ctx.wslDistro } : {};
}

/**
 * The shell a one-shot runs in. The Shell tab's Code mode follows its picker
 * (PowerShell or a WSL distro on Windows); a Code-tab session runs in its own
 * distro, or the host's default shell, never whatever the Shell tab last chose.
 */
export function ctxShell(ctx: {
	shellMode?: boolean;
	wslDistro?: string | null;
}): ShellSelection | null {
	if (ctx.shellMode) return getSettings().shellSelection;
	return ctx.wslDistro ? { kind: 'wsl', distro: ctx.wslDistro } : null;
}

/**
 * The `workdir` for the workdir-relative fs commands: a WSL Code session's
 * root as its distro's share (Rust checks paths there as Linux paths, inside
 * the root), else the working directory.
 */
export function fsWorkdir(ctx: {
	shellMode?: boolean;
	workingDir?: string | null;
	wslDistro?: string | null;
}): string | null {
	const root = ctx.workingDir ?? null;
	return root && !ctx.shellMode ? ioRoot(root, ctx.wslDistro) : root;
}

/**
 * A target a background task can write with no turn behind it: a Code
 * session's project becomes its folder, which is what `writeSaved` writes
 * into for it anyway.
 */
export function detachedTarget(
	target: SaveTarget,
	ctx: Parameters<typeof fsWorkdir>[0]
): SaveTarget {
	if (target.mode === 'chat') return target;
	const workdir = fsWorkdir(ctx);
	return workdir
		? { mode: 'chat', workdir, path: target.path, overwrite: target.overwrite }
		: target;
}

/**
 * The folder a tool call works in, as the host reaches it: a Linux path in a
 * WSL distro (a Code session's, or a Shell tab's on its picker's distro)
 * becomes the distro's share. For host-side reads of a repo (`.git`,
 * `AGENTS.md`, project skills).
 */
export function ctxHostCwd(ctx: {
	shellMode?: boolean;
	shellCwd?: string | null;
	workingDir?: string | null;
	wslDistro?: string | null;
}): string | null {
	// A shell's cwd, when there is one, is where the work is.
	if (ctx.shellCwd) return hostCwd(ctx.shellCwd);
	return fsWorkdir(ctx);
}

/** A Shell tab's cwd as the host reaches it (see `ctxHostCwd`). */
export function hostCwd(cwd: string | null): string | null {
	if (!cwd?.startsWith('/')) return cwd;
	return ioRoot(cwd, wslDistroArg().wslDistro);
}

/** The folder a tool call's relative paths start from: the shell's cwd, or the Code session's. */
export function ctxCwd(ctx: {
	shellMode?: boolean;
	shellCwd?: string | null;
	workingDir?: string | null;
}): string | null {
	return ctx.shellMode ? (ctx.shellCwd ?? null) : (ctx.workingDir ?? null);
}

/** Stands in for the folder when a turn has none, so relative paths still normalise. */
const NO_FOLDER = '/\u0000';

/**
 * A path as `writablePaths` holds it: relative to the turn's folder, forward
 * slashes, no `./`, `..` resolved, case kept. An absolute path inside the
 * folder becomes relative; one outside it (or the folder itself) is null.
 */
export function writableKey(
	ctx: Pick<ToolContext, 'shellMode' | 'shellCwd' | 'workingDir'>,
	path: string
): string | null {
	return relativeToRoot(ctxCwd(ctx) ?? NO_FOLDER, path);
}

/**
 * Why a write to `relPath` is refused under `ctx.writablePaths`, or null when
 * the turn has no limit or the path is on it. Compared after normalising both
 * sides (`writableKey`), so `./a/b.js` matches `a/b.js`.
 */
export function writeOutsideLimit(
	ctx: Pick<ToolContext, 'shellMode' | 'shellCwd' | 'workingDir' | 'writablePaths'>,
	relPath: unknown
): string | null {
	const limit = ctx.writablePaths;
	if (!limit) return null;
	const path = typeof relPath === 'string' ? relPath.trim() : '';
	const key = path ? writableKey(ctx, path) : null;
	if (key !== null && limit.some((p) => writableKey(ctx, p) === key)) return null;
	const list = limit.length ? limit.join(', ') : 'nothing';
	return `You may write only: ${list}. Write ${key ?? (path || '(empty path)')}'s content into one of those instead.`;
}

/**
 * Why a write to `relPath` is refused because a running 3D delegate owns it
 * (`delegateHolds.ts`), or null. A turn whose `writablePaths` name the file
 * is that delegate, and may.
 */
export function heldByDelegate(
	ctx: Pick<ToolContext, 'shellMode' | 'shellCwd' | 'workingDir' | 'writablePaths'>,
	relPath: unknown
): string | null {
	const cwd = ctxCwd(ctx);
	const path = typeof relPath === 'string' ? relPath.trim() : '';
	const key = cwd && path ? writableKey(ctx, path) : null;
	if (!cwd || key === null) return null;
	const label = delegateHolding(cwd, key);
	if (!label) return null;
	if (ctx.writablePaths?.some((p) => writableKey(ctx, p) === key)) return null;
	return heldFileRefusal(key, label);
}

/** What Rust says when a path leaves the folder the file tools are confined to. */
const OUTSIDE_FOLDER = 'path escapes working directory';

/**
 * The model's next step after `OUTSIDE_FOLDER`. On its own the error left a
 * model to try relative paths and Python before telling the user anything
 * (#687): it is a boundary, so say so, and say what the user can do about it.
 * A job has no user to tell, and a model there looped on putting its own
 * probe scripts and logs in /tmp (#1116), so it says where those go too: the
 * scratch folder (`scratch.ts`).
 */
const OUTSIDE_FOLDER_HINT =
	'File tools only reach the working directory and what is inside it, so another spelling of the path will not get there either. ' +
	"A file of your own, such as a probe script, a command's captured output or a commit message, goes in the scratch folder your instructions name, by its absolute path: leave it there, the app clears it. " +
	"For a file of the user's, tell the user: they can copy the file into the working directory, or choose a folder that contains it (in Chat, the folder icon in the chat box; in the Code tab, a session on that folder). " +
	'In a job run, with no one to ask, carry on without it.';

/**
 * Format a tool error as `<command> failed: <reason>`. Pulls `e.message`
 * when available so DOMException / Error instances surface a clean
 * string instead of `[object Object]`. The result is the JSON-encoded
 * error envelope the model expects.
 */
export function toolInvokeError(command: string, e: unknown): string {
	const reason = errMessage(e);
	const hint = reason.includes(OUTSIDE_FOLDER) ? `. ${OUTSIDE_FOLDER_HINT}` : '';
	return toolError(`${command} failed: ${reason}${hint}`);
}

/**
 * Run an internal LLM call (used by `research_url`, `email_summarize_message`)
 * with the user-configured sampling params. Returns the assistant's content,
 * trimmed, with any `<think>…</think>` reasoning block removed. Callers decide
 * what to do with an empty string. The optional `signal` propagates user aborts.
 *
 * Thinking is forced OFF for sub-agents regardless of the global toggle. These
 * are single-shot extraction/summarization tasks with a fixed token budget —
 * reasoning here is pure waste: it burns the whole `maxTokens` on a `<think>`
 * block (truncating the actual findings before they're emitted) and, because
 * the combined content ships back verbatim as the tool result, dumps the raw
 * chain-of-thought into the orchestrator's context. Disabling it makes the
 * sub-agent answer directly and keeps the returned findings compact.
 */
export async function runSubAgent(
	messages: ChatMessage[],
	maxTokens: number,
	signal?: AbortSignal,
	backend?: BackendOverride | null,
	runInSlot?: <T>(fn: () => Promise<T>) => Promise<T>
): Promise<string> {
	// On the calling turn's model: a job's own server, or Settings when the
	// turn has no override (chat).
	const descriptor = resolveBackendDescriptor(backend ?? undefined);
	const sampling = getSamplingParams(descriptor);
	const call = () =>
		chatCompletion(
			{
				messages,
				backend: backend ?? undefined,
				...sampling,
				max_tokens: maxTokens,
				// Force thinking off (second arg) rather than inheriting the global setting.
				chat_template_kwargs: getChatTemplateKwargs(descriptor, false)
			},
			signal
		);
	const response = runInSlot ? await runInSlot(call) : await call();
	// Defensively strip any reasoning block: some models/backends emit an inline
	// <think>…</think> even with the template kwarg set, and the API layer also
	// packs a separate reasoning_content field into one. Either way the caller
	// wants only the findings.
	return stripThinkBlocks(response.content).trim();
}

/**
 * Default a scheme-less URL to https. Models copy URLs the way users
 * write them — `example.com/page`, `www.nytimes.com/...` — which
 * `url::Url::parse` on the Rust side rejects as "Invalid URL". Only
 * strings that plausibly start with a hostname are touched; anything
 * already carrying a scheme (or not URL-shaped) passes through for the
 * backend to reject with its normal error.
 */
/** Ask the user something, giving the turn's slot back while they decide. */
export function waitOnUser<T>(
	ctx: Pick<ToolContext, 'releaseSlot'>,
	ask: () => Promise<T>
): Promise<T> {
	ctx.releaseSlot?.();
	return ask();
}

export function ensureUrlScheme(url: string): string {
	if (typeof url !== 'string') return url;
	const trimmed = url.trim();
	if (/^[a-z][a-z0-9+.-]*:/i.test(trimmed)) return trimmed; // has a scheme
	if (/^[a-z0-9-]+(\.[a-z0-9-]+)+(?=[/:?#]|$)/i.test(trimmed)) return `https://${trimmed}`;
	return trimmed;
}

/**
 * Invoke the Rust-side `proxy_fetch` command with the standard payload
 * (url + caller + the web search proxy). Caller identifies the
 * originating tool for the proxy state's per-call accounting.
 *
 * Returns the page text plus the hero image the page declares about itself
 * (`og:image` and friends), harvested during the parse Rust was doing anyway.
 * Nothing is downloaded for the image here — the URL is only carried forward,
 * and is fetched only if the model goes on to cite it.
 */
export async function proxyFetch(url: string, caller: string): Promise<FetchedPage> {
	return invoke<FetchedPage>('proxy_fetch', {
		url: ensureUrlScheme(url),
		caller,
		proxy: getSearchProxy()
	});
}
