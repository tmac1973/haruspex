/**
 * The tools this window hosts for a `haruspex-core` turn it starts.
 *
 * Core runs the agent loop in Rust and has its own tools. Some tools only
 * exist here: they render in the WebView, open a window, wait on a dialog, or
 * are implemented in TypeScript against this window's stores. For those, the
 * window that starts a turn tells core, with the turn, which of them the turn
 * is offered (`desktopTurnOptions`, decided by the same registry filters the
 * turn's own tool list uses) and what they run with (`beginHostedTurn`). Core
 * offers the model those schemas as they are and sends each call back here
 * (`webviewExecutor.ts`).
 *
 * So a hosted tool has one schema, one implementation and one offering rule,
 * all in `#lib/agent/tools`. A turn no window started (a remote one, a job
 * while the app is in the tray) is not offered them at all.
 */
import { getToolSchemas } from '#lib/agent/tools/index.ts';
import type { ToolContext } from '#lib/agent/tools/index.ts';
import { turnSchemaOpts, type TurnToolsInput } from '#lib/agent/loop/turnTools.ts';
import { parseMcpToolName } from '#lib/agent/tools/_mcpNames.ts';
import type { DesktopTurnOptions } from '#lib/ipc/gen/DesktopTurnOptions.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';

/**
 * Every tool hosted here, by name. A name also registered in Rust is the
 * Rust tool's Desktop counterpart: core runs this one while the window is
 * there, and its own when no window is.
 *
 * Not here, and so not offered on a core turn:
 *
 * - `delegate_3d` starts a sub-agent, and the TypeScript loop gives each call
 *   what that takes (`agent/loop/toolCalls.ts`): the call's id, which keys
 *   the sub-agent's card to its step and names its background task; the
 *   turn's count of sub-agents started; and the session's `onSubtask`,
 *   `onSubtaskUsage` and `startBackgroundSubtask`. A hosted call has none of
 *   them. `core://external-tool-request` carries no call id, and the context
 *   a core Code turn registers (`stores/code/coreDriver.ts`) has no sub-agent
 *   callbacks. Hosting it takes both, plus the step the card is drawn on.
 *
 * Nor is `draw_texture`, a job's tool (category `'job'`) pinned in by the 3D
 * models job's allowlist: core has its own (`tools/native/draw_texture.rs`,
 * family `job`), which needs no window, so a core job turn that names it runs
 * that one whether a window is open or not.
 */
export const WEBVIEW_HOSTED_TOOLS: ReadonlySet<string> = new Set([
	// Code helpers and handoffs: a render, a preview window, another tab.
	'check_3d',
	'show_preview',
	'open_in_editor',
	'open_in_shell',
	'make_asset',
	// A dialog the user finishes: the job editor, the compose window.
	'propose_job',
	'email_compose',
	// Email, as one family: the ids one tool returns are the next one's input.
	'email_list_recent',
	'email_read_full',
	'email_summarize_message',
	// Pages as pictures, and the terminal as one.
	'fs_read_pdf_pages',
	'shell_snapshot',
	// Cameras: which ones a model may see is decided here (`_cameraGate.ts`).
	'camera_list',
	'camera_snapshot',
	'camera_listen',
	'camera_look',
	'camera_look_around',
	'camera_save_preset',
	'camera_log',
	// Video and audio: Settings → Video editing, the whisper lease, progress.
	'video_probe',
	'video_project_read',
	'video_cut',
	'video_edit',
	'video_render',
	'video_normalize',
	'video_captions',
	'video_chapters',
	'video_frames',
	'video_scenes',
	'video_silences',
	'video_speech_edits',
	'video_still',
	'video_thumbnail',
	'video_transcribe',
	'transcribe_audio',
	'voice_from_clip'
]);

/**
 * What this window decides for a turn with these options, from the one tool
 * list the registry's filters give it: the hosted tools it is offered, and
 * the MCP tools it may use (Settings → MCP servers: the servers on for this
 * tab or session, and each server's tools that are switched on). Without the
 * second list core would offer every tool of every connected server.
 *
 * The MCP tools are hosted too. Here they ask as the user set them to (a
 * tool the server marks read-only, one the user chose Always allow for,
 * Playwright opening a local page), name the server, save a named
 * screenshot, and put a server's own questions to the user
 * (`agent/tools/mcp.ts`). Core's own MCP bridge, for a turn no window
 * started, asks about every call.
 */
export function desktopTurnOptions(turn: TurnToolsInput): DesktopTurnOptions {
	const offered = getToolSchemas(turnSchemaOpts(turn));
	const names = offered.map((schema) => schema.function.name);
	const isMcp = (name: string) => parseMcpToolName(name) !== null;
	return {
		hostedTools: offered.filter(
			(schema) => WEBVIEW_HOSTED_TOOLS.has(schema.function.name) || isMcp(schema.function.name)
		),
		mcpTools: names.filter(isMcp),
		backend: (turn.backend as DesktopTurnOptions['backend']) ?? null
	};
}

/**
 * What a turn's hosted tools run with: a `ToolContext` less the parts each
 * call gets fresh (`pendingImages`, `signal`).
 */
export type HostedTurnContext = Omit<ToolContext, 'pendingImages' | 'signal'>;

const turns = new Map<string, HostedTurnContext>();

/**
 * Register the context `sessionId`'s hosted tools run with, for as long as
 * its turn runs. Returns the function that ends it.
 */
export function beginHostedTurn(sessionId: string, context: HostedTurnContext): () => void {
	turns.set(sessionId, context);
	return () => {
		if (turns.get(sessionId) === context) turns.delete(sessionId);
	};
}

/** A turn this window is about to send core, set up here first. */
export interface HostedTurn {
	/** What to send with the turn (`desktop`); null from a browser. */
	desktop: DesktopTurnOptions | null;
	/** Call when the turn ends, whichever way it ends. */
	end: () => void;
}

/**
 * Set up the turn this window is about to send core: decide what it is
 * offered from `turn`, and register `context` for its hosted tools' calls.
 * In a browser (Remote control's page) there is nothing to decide: the tools
 * and the settings belong to the computer running Haruspex, not to the page.
 */
export function startHostedTurn(
	sessionId: string,
	turn: TurnToolsInput,
	context: HostedTurnContext
): HostedTurn {
	if (!isTauriRuntime()) return { desktop: null, end: () => {} };
	return { desktop: desktopTurnOptions(turn), end: beginHostedTurn(sessionId, context) };
}

/** The context of `sessionId`'s running turn, when this window started it. */
export function hostedTurnContext(sessionId: string): HostedTurnContext | undefined {
	return turns.get(sessionId);
}
