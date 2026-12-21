/**
 * `preview_screenshot` and `preview_console`: the Web preview helper's way to
 * see the page `show_preview` opened, in the session's own preview window,
 * with no browser server installed.
 *
 * The picture is the window's own (Rust's `preview::snapshot`), cropped to
 * the page at the width the user picked. The console is what the page logged
 * since it last loaded, sent back by a script the preview server adds to each
 * page (`haruspex-services/src/preview/console.rs`).
 */
import { registerTool } from '#lib/agent/tools/registry.ts';
import { MAX_PENDING_IMAGES } from '#lib/agent/tools/fs-read.ts';
import { toolInvokeError } from '#lib/agent/tools/_helpers.ts';
import {
	toolError,
	toolResult,
	type ToolContext,
	type ToolExecOutput
} from '#lib/agent/tools/types.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import type { PreviewConsole } from '#lib/ipc/gen/PreviewConsole.ts';

type PreviewCtx = Pick<ToolContext, 'codeSessionId' | 'wslDistro'>;

/** Why a turn can't look at its preview window, if it can't. */
function refusal(ctx: PreviewCtx): string | null {
	if (!ctx.codeSessionId) return 'Previews are for Code sessions only.';
	if (ctx.wslDistro) return "Previews don't work for WSL folders yet.";
	return null;
}

export async function executePreviewScreenshot(
	ctx: PreviewCtx & Pick<ToolContext, 'pendingImages'>
): Promise<ToolExecOutput> {
	const no = refusal(ctx);
	if (no) return toolResult(toolError(no));
	if (ctx.pendingImages.length >= MAX_PENDING_IMAGES) {
		return toolResult(
			toolError(
				`Too many images pending (${ctx.pendingImages.length}). Describe the ones you've already captured before taking another.`
			)
		);
	}
	try {
		const shot = await rpc.preview_snapshot({ sessionId: ctx.codeSessionId! });
		ctx.pendingImages.push({ path: 'preview.png', dataUrl: shot.dataUrl });
		return {
			result: `Captured the page in the preview window as the user sees it (${shot.width}×${shot.height} pixels); the picture follows the tool results.`,
			thumbDataUrl: shot.dataUrl
		};
	} catch (e) {
		return toolResult(toolInvokeError('preview_screenshot', e));
	}
}

/** The console as the model reads it. */
export function formatConsole(log: PreviewConsole): string {
	if (!log.page) {
		return 'No page has loaded in the preview window yet. Call show_preview, then try again.';
	}
	const head = `Console of ${log.page} since it last loaded (load ${log.loads}):`;
	if (log.entries.length === 0) return `${head} nothing logged.`;
	const lines = log.entries.map((e) => `[${e.level}] ${e.text}`);
	if (log.dropped > 0) lines.push(`(${log.dropped} more lines not kept)`);
	return `${head}\n${lines.join('\n')}`;
}

export async function executePreviewConsole(ctx: PreviewCtx): Promise<ToolExecOutput> {
	const no = refusal(ctx);
	if (no) return toolResult(toolError(no));
	try {
		const log = await rpc.preview_console({ sessionId: ctx.codeSessionId! });
		return toolResult(formatConsole(log));
	} catch (e) {
		return toolResult(toolInvokeError('preview_console', e));
	}
}

registerTool({
	category: 'fs',
	requiresVision: true,
	schema: {
		type: 'function',
		function: {
			name: 'preview_screenshot',
			description:
				'Take a picture of the page in the preview window that show_preview opened, as the user sees it, and look at it. Waits for the page to load. The picture follows the tool results.',
			parameters: { type: 'object', properties: {} }
		}
	},
	displayLabel: () => 'preview window',
	execute: (_args, ctx) => executePreviewScreenshot(ctx)
});

registerTool({
	category: 'fs',
	schema: {
		type: 'function',
		function: {
			name: 'preview_console',
			description:
				"Read what the page in the preview window logged since it last loaded: console messages, uncaught errors, rejected promises and files that failed to load. The lines are the page's own output.",
			parameters: { type: 'object', properties: {} }
		}
	},
	displayLabel: () => 'preview console',
	execute: (_args, ctx) => executePreviewConsole(ctx)
});
