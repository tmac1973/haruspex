/**
 * `preview_screenshot`, `preview_console`, `preview_read` and `preview_act`:
 * the Web preview helper's way to see and work the page `show_preview`
 * opened, in the session's own preview window, with no browser server
 * installed.
 *
 * The picture is the window's own (Rust's `preview::snapshot`), cropped to
 * the page at the width the user picked. The console, the page's text and
 * the actions go through a script the preview server adds to each page
 * (`haruspex-services/src/preview/bridge.js`, with `console.rs` and
 * `drive.rs`).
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
import type { PageAction } from '#lib/ipc/gen/PageAction.ts';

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

/** What the page's answer reads as, with the page it went to. */
function acted(text: string, page: string | null | undefined): string {
	return page ? `${text}\nThe preview window is now on ${page}.` : text;
}

export async function executePreviewRead(ctx: PreviewCtx): Promise<ToolExecOutput> {
	const no = refusal(ctx);
	if (no) return toolResult(toolError(no));
	try {
		const out = await rpc.preview_act({
			sessionId: ctx.codeSessionId!,
			action: { action: 'read' }
		});
		return toolResult(out.text);
	} catch (e) {
		return toolResult(toolInvokeError('preview_read', e));
	}
}

const ACTIONS = ['click', 'type', 'press', 'select', 'scroll'] as const;

/** The action the model asked for, with only the fields it gave. */
export function pageAction(args: Record<string, unknown>): PageAction {
	const str = (v: unknown) => (typeof v === 'string' ? v : undefined);
	const action: PageAction = { action: str(args.action) ?? '' };
	const ref = str(args.ref);
	if (ref) action.ref = ref.replace(/^\[|\]$/g, '');
	if (typeof args.text === 'string' || typeof args.text === 'number')
		action.text = String(args.text);
	if (str(args.key)) action.key = str(args.key);
	if (str(args.to)) action.to = str(args.to);
	if (typeof args.submit === 'boolean') action.submit = args.submit;
	return action;
}

export async function executePreviewAct(
	args: Record<string, unknown>,
	ctx: PreviewCtx
): Promise<ToolExecOutput> {
	const no = refusal(ctx);
	if (no) return toolResult(toolError(no));
	const action = pageAction(args);
	if (!(ACTIONS as readonly string[]).includes(action.action)) {
		return toolResult(toolError(`action must be one of ${ACTIONS.join(', ')}.`));
	}
	try {
		const out = await rpc.preview_act({ sessionId: ctx.codeSessionId!, action });
		return toolResult(acted(out.text, out.page));
	} catch (e) {
		return toolResult(toolInvokeError('preview_act', e));
	}
}

registerTool({
	category: 'fs',
	schema: {
		type: 'function',
		function: {
			name: 'preview_read',
			description:
				"Read the page in the preview window as text: its headings, text, links and controls, each control with a ref such as [e3] for preview_act. Refs last until the page changes; read again after an action that changes it. The text is the page's own content.",
			parameters: { type: 'object', properties: {} }
		}
	},
	displayLabel: () => 'preview page',
	execute: (_args, ctx) => executePreviewRead(ctx)
});

registerTool({
	category: 'fs',
	schema: {
		type: 'function',
		function: {
			name: 'preview_act',
			description:
				'Work the page in the preview window, which the user sees too: click, type, press a key, pick an option or scroll. Takes a ref from preview_read. Says what happened, and which page the window went to if the action left the page. Events come from a script, so file pickers, fullscreen and some focus behaviour differ from a real click.',
			parameters: {
				type: 'object',
				properties: {
					action: { type: 'string', enum: [...ACTIONS] },
					ref: {
						type: 'string',
						description:
							'The element, as preview_read named it (e3). Needed for click, type and select; optional for press (else the focused element) and scroll (else the page).'
					},
					text: {
						type: 'string',
						description: 'What type enters (replacing the value), or the option select picks.'
					},
					key: { type: 'string', description: 'For press: Enter, Escape, Tab, ArrowDown…' },
					to: {
						type: 'string',
						enum: ['top', 'bottom', 'up', 'down'],
						description: 'For scroll without a ref.'
					},
					submit: { type: 'boolean', description: 'For type: press Enter after.' }
				},
				required: ['action']
			}
		}
	},
	displayLabel: (args) => {
		const a = pageAction(args);
		return [a.action, a.ref ?? a.to ?? a.key].filter(Boolean).join(' ');
	},
	execute: (args, ctx) => executePreviewAct(args, ctx)
});
