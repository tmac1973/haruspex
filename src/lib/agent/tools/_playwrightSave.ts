/**
 * A file a Playwright tool saves at the name the model gives it
 * (`browser_evaluate`, `browser_snapshot`, `browser_pdf_save`, …).
 *
 * Playwright resolves that name against its own working folder — the
 * server's folder in the app's data, never the user's project — and refuses
 * any path outside it. A model that saved `frames.json` there can't read it
 * with its file tools, and copying it out with the shell asks the user every
 * time. So the call is sent with the name pointed at a fresh folder inside
 * the server's own, where Playwright may write, and Rust then moves the file
 * to the name the model asked for in the turn's folder: a Code session's
 * project, or Chat's working folder. Core turns do the same
 * (`haruspex_core::tools::mcp::saved`).
 *
 * `browser_take_screenshot` is handled apart (`_playwrightShot.ts`), since
 * its picture also goes to the model. Matched by the tool's name and its
 * `filename` parameter rather than by the catalog entry, so a Playwright
 * server added by hand behaves the same.
 */
import { invoke } from '@tauri-apps/api/core';
import type { McpToolDescriptor } from '#lib/ipc/gen/McpToolDescriptor.ts';
import type { ToolContext } from '#lib/agent/tools/types.ts';
import { isSaveTarget, prepareSave } from '#lib/agent/tools/_saveGenerated.ts';
import { createdScope, trackWrite } from '#lib/agent/tools/_created.ts';
import { fsWorkdir } from '#lib/agent/tools/_helpers.ts';
import { refusalText } from '#lib/agent/tools/_playwrightShot.ts';
import { errMessage } from '#lib/utils/error.ts';

/**
 * Playwright tools that write a file at `filename` during the call. Not
 * `browser_start_video`, whose file is written when the video stops, nor
 * `browser_run_code_unsafe` and `browser_set_storage_state`, which read one.
 * Kept equal to `SAVING_TOOLS` in Rust.
 */
export const SAVING_TOOLS: ReadonlySet<string> = new Set([
	'browser_snapshot',
	'browser_console_messages',
	'browser_evaluate',
	'browser_find',
	'browser_network_requests',
	'browser_network_request',
	'browser_pdf_save',
	'browser_storage_state'
]);

/** The name a call asks to save at; null for any other call. */
export function savedFileName(
	descriptor: Pick<McpToolDescriptor, 'name' | 'inputSchema'>,
	args: Record<string, unknown>
): string | null {
	if (!SAVING_TOOLS.has(descriptor.name)) return null;
	const schema = descriptor.inputSchema as { properties?: Record<string, unknown> } | null;
	if (!schema?.properties || !('filename' in schema.properties)) return null;
	const filename = typeof args.filename === 'string' ? args.filename.trim() : '';
	return filename || null;
}

/** A save on its way: the name sent to the server, and the one asked for. */
export interface StagedSave {
	serverId: string;
	staged: string;
	filename: string;
	tool: string;
}

/**
 * Point the call's `filename` into the server's own folder. Null leaves the
 * call as it is: nothing to save, or a server with no folder here.
 */
export async function stageSave(
	serverId: string,
	descriptor: Pick<McpToolDescriptor, 'name' | 'inputSchema'>,
	args: Record<string, unknown>
): Promise<{ args: Record<string, unknown>; save: StagedSave } | null> {
	const filename = savedFileName(descriptor, args);
	if (!filename) return null;
	let staged: string | null;
	try {
		staged = await invoke<string | null>('mcp_saved_file_stage', { id: serverId, filename });
	} catch (e) {
		console.warn('[mcp] could not stage a saved file:', errMessage(e));
		return null;
	}
	if (!staged) return null;
	return {
		args: { ...args, filename: staged },
		save: { serverId, staged, filename, tool: descriptor.name }
	};
}

/** The result text with the staged name, as Playwright links it, replaced. */
export function relink(text: string, save: Pick<StagedSave, 'staged' | 'filename'>): string {
	return text
		.split(save.staged)
		.join(save.filename)
		.split(save.staged.replaceAll('/', '\\'))
		.join(save.filename);
}

/** Drop a staged file that will not be saved. */
export async function discardSave(save: StagedSave): Promise<void> {
	try {
		await invoke('mcp_saved_file_discard', { id: save.serverId, staged: save.staged });
	} catch (e) {
		console.warn('[mcp] could not remove a staged file:', errMessage(e));
	}
}

/**
 * Move the staged file to the name the model gave; the line to add to the
 * result. The caller discards the staged file whatever happens here.
 */
export async function keepSave(save: StagedSave, ctx: ToolContext): Promise<string> {
	const { filename } = save;
	// A file saved again after a fix keeps its name, as Playwright's own would.
	const target = await prepareSave(filename, true, ctx, save.tool);
	if (!isSaveTarget(target)) return `Not saved as ${filename}: ${refusalText(target.result)}`;
	const workdir = target.mode === 'chat' ? target.workdir : fsWorkdir(ctx);
	if (!workdir) return `Not saved as ${filename}: there is no folder to save into.`;
	const scope = target.mode === 'chat' ? (target.scope ?? null) : createdScope(ctx);
	try {
		await trackWrite(scope, workdir, target.path, target.overwrite, () =>
			invoke('mcp_saved_file_save', {
				id: save.serverId,
				staged: save.staged,
				workdir,
				relPath: target.path,
				overwrite: target.overwrite
			})
		);
	} catch (e) {
		return `Not saved as ${filename}: ${errMessage(e)}`;
	}
	ctx.filesWrittenThisTurn.add(target.path);
	return `Saved as ${target.path} in the working folder.`;
}

/** Where Playwright puts a file it names itself, inside its own folder. */
const SERVER_OUTPUT_DIR = '.playwright-mcp';

/**
 * A file Playwright named itself (a screenshot or PDF taken without a name,
 * the console log, a download) is in its own folder too. Rust copies each one
 * the result links into `.haruspex/playwright/` in the turn's folder, which
 * git ignores, and the links are pointed there. A read-only Code session, or
 * a turn with no folder, keeps the text as it is.
 */
export async function bringOutputs(
	serverId: string,
	text: string,
	ctx: ToolContext
): Promise<string> {
	if (!text.includes(SERVER_OUTPUT_DIR) || ctx.codeReadOnly || ctx.shellMode) return text;
	const workdir = fsWorkdir(ctx);
	if (!workdir) return text;
	try {
		return await invoke<string>('mcp_outputs_bring', { id: serverId, text, workdir });
	} catch (e) {
		console.warn('[mcp] could not copy Playwright output:', errMessage(e));
		return text;
	}
}
