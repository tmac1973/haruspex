/**
 * `show_preview`: the Web preview helper's tool (Settings → Code → Helpers).
 * Opens an `.html` file from the Code session's folder in that session's
 * preview window and returns its address. The model looks at the window with
 * `preview_screenshot` and `preview_console` (`#lib/agent/tools/preview.ts`);
 * the Playwright server's `browser_navigate` can open the same address
 * without asking, to click and type in it. Rust's preview server checks the
 * path (`haruspex-services/src/preview/`); this makes it relative and refuses
 * what can't have a window here.
 */
import { ctxCwd, labelArg } from '#lib/agent/tools/_helpers.ts';
import { registerTool } from '#lib/agent/tools/registry.ts';
import {
	toolError,
	toolResult,
	type ToolContext,
	type ToolExecOutput
} from '#lib/agent/tools/types.ts';
import type { ToolDefinition } from '#lib/api.ts';
import { relativeToRoot } from '#lib/code/paths.ts';
import { openPreview } from '#lib/preview/open.ts';
import { errMessage } from '#lib/utils/error.ts';

export const SHOW_PREVIEW_DESCRIPTION =
	"Open an .html file from the project in a preview window the user sees. It reloads when the page's files change, so call it once per page. Returns the page's address.";

/** A Playwright tool by its own name, bare or as `mcp__<server>__<name>`. */
function findTool(schemas: ToolDefinition[], name: string): string | undefined {
	return schemas.map((t) => t.function.name).find((n) => n === name || n.endsWith(`__${name}`));
}

/**
 * How to look at the page: the preview window's own tools, and Playwright's
 * for clicking in it when this turn holds them back. Without the second
 * part a model that wanted to use the page wrote its own Playwright script,
 * against whatever copy it could find on the machine. Nothing about
 * Playwright when its tools are already loaded (their schemas say it) or not
 * installed.
 */
export function screenshotHint(
	ctx: Pick<ToolContext, 'deferredTools' | 'visionSupported'>
): string {
	const look =
		ctx.visionSupported === false
			? '\nCall preview_read to read the page, preview_act to click or type in it, and preview_console to read what it logged.'
			: '\nCall preview_screenshot to see the page as the user does, preview_read and preview_act to read it and click or type in it, and preview_console to read what it logged.';
	for (const family of ctx.deferredTools ?? []) {
		const go = findTool(family.schemas, 'browser_navigate');
		const click = findTool(family.schemas, 'browser_click');
		if (go && click) {
			return (
				look +
				` To click or type in it, call load_tools with family "${family.id}", then through ` +
				`use_tool open this address with ${go}.`
			);
		}
	}
	return look;
}

export async function executeShowPreview(
	args: Record<string, unknown>,
	ctx: Pick<
		ToolContext,
		| 'codeSessionId'
		| 'wslDistro'
		| 'shellMode'
		| 'shellCwd'
		| 'workingDir'
		| 'deferredTools'
		| 'visionSupported'
	>
): Promise<ToolExecOutput> {
	const root = ctxCwd(ctx);
	if (!ctx.codeSessionId || !root)
		return toolResult(toolError('Previews are for Code sessions only.'));
	if (ctx.wslDistro) return toolResult(toolError("Previews don't work for WSL folders yet."));
	const given = typeof args.path === 'string' ? args.path.trim() : '';
	if (!given) return toolResult(toolError('Give the path of an .html file.'));
	const rel = relativeToRoot(root, given);
	if (rel === null || rel === '')
		return toolResult(toolError(`Not inside the session folder: ${given}`));
	try {
		const url = await openPreview(ctx.codeSessionId, root, rel);
		return toolResult(
			`Opened ${rel} in the preview window on this computer. Address: ${url}` + screenshotHint(ctx)
		);
	} catch (e) {
		return toolResult(toolError(errMessage(e)));
	}
}

registerTool({
	category: 'fs',
	schema: {
		type: 'function',
		function: {
			name: 'show_preview',
			description: SHOW_PREVIEW_DESCRIPTION,
			parameters: {
				type: 'object',
				properties: {
					path: {
						type: 'string',
						description: 'The .html file, relative to the project.'
					}
				},
				required: ['path']
			}
		}
	},
	displayLabel: labelArg('path'),
	execute: executeShowPreview
});
