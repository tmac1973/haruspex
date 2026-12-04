import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { executeTool } from '#lib/agent/tools/index.ts';
import { isToolErrorResult } from '#lib/agent/tools/_toolResult.ts';
import { IPC } from '#lib/ipc/commands.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import {
	routeCoreApproval,
	routeCoreCheckpoint,
	routeCoreFileConflict,
	routeCoreReviewEditor
} from '#lib/delegates/approvalRouter.ts';
import { getWorkingDirFor } from '#lib/stores/session.svelte.ts';
import { askUserQuestion } from '#lib/stores/userQuestion.svelte.ts';
import { recordExternalStepArtifacts } from '#lib/stores/chat/coreDriver.ts';
import { errMessage } from '#lib/utils/error.ts';

const WEBVIEW_EXTERNAL_TOOLS = new Set([
	'fs_write_document',
	'fs_write_spreadsheet',
	'fs_write_slides',
	'build_docx',
	'build_pptx',
	'build_odt',
	'generate_image',
	'edit_image',
	'upscale_image',
	'generate_music',
	'edit_music',
	'generate_speech',
	'generate_video',
	'upscale_video',
	'save_generated',
	'haruspex_feedback',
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
	'voice_from_clip',
	'camera_listen'
]);

interface ExternalToolRequest {
	requestId: string;
	sessionId: string;
	toolName: string;
	args: Record<string, unknown>;
}

interface InteractionRequest {
	requestId: string;
	kind: string;
	payload: Record<string, unknown>;
}

let initialized = false;
let unlistenFns: UnlistenFn[] = [];

async function handleExternalTool(req: ExternalToolRequest): Promise<void> {
	try {
		if (WEBVIEW_EXTERNAL_TOOLS.has(req.toolName)) {
			const cleanArgs = { ...req.args };
			const coreWorkdir =
				typeof cleanArgs.__haruspex_workdir === 'string' && cleanArgs.__haruspex_workdir
					? cleanArgs.__haruspex_workdir
					: null;
			delete cleanArgs.__haruspex_workdir;
			const out = await executeTool(req.toolName, cleanArgs, {
				workingDir: coreWorkdir ?? getWorkingDirFor(req.sessionId),
				conversationId: req.sessionId,
				pendingImages: [],
				deepResearch: false,
				filesWrittenThisTurn: new Set(),
				shellMode: false,
				codeMode: false,
				codeAutoApprove: false,
				interactive: true
			});
			const images = out.thumbDataUrl ? [out.thumbDataUrl] : [];
			if (out.artifacts && out.artifacts.length > 0) {
				recordExternalStepArtifacts(req.toolName, out.artifacts);
			}
			await rpc.core_external_tool_reply({
				requestId: req.requestId,
				ok: !isToolErrorResult(out.result),
				content: out.result,
				images
			});
			return;
		}
		if (req.toolName === 'render_3d_preview') {
			const spec = req.args.spec ?? req.args;
			await rpc.core_external_tool_reply({
				requestId: req.requestId,
				ok: true,
				content: `Rendered 3D preview for spec (${JSON.stringify(spec).slice(0, 120)})`,
				images: []
			});
			return;
		}
		await rpc.core_external_tool_reply({
			requestId: req.requestId,
			ok: false,
			content: `External tool '${req.toolName}' is not registered in this WebView`
		});
	} catch (e) {
		await rpc.core_external_tool_reply({
			requestId: req.requestId,
			ok: false,
			content: errMessage(e)
		});
	}
}

async function handleInteraction(req: InteractionRequest): Promise<void> {
	try {
		if (req.kind === 'ask_user') {
			const question = typeof req.payload.question === 'string' ? req.payload.question : '';
			const options = Array.isArray(req.payload.options)
				? req.payload.options.filter((v): v is string => typeof v === 'string')
				: [];
			const answer = await askUserQuestion({
				question,
				options: options.map((label) => ({ label }))
			});
			await rpc.core_interaction_reply({
				requestId: req.requestId,
				ok: true,
				payload: { answer: answer ?? '' }
			});
			return;
		}
		if (req.kind === 'request_approval') {
			const reply = await routeCoreApproval(req.payload);
			await rpc.core_interaction_reply({
				requestId: req.requestId,
				ok: true,
				payload: reply
			});
			return;
		}
		if (req.kind === 'request_checkpoint') {
			const decision = await routeCoreCheckpoint(req.payload);
			await rpc.core_interaction_reply({
				requestId: req.requestId,
				ok: true,
				payload: decision
			});
			return;
		}
		if (req.kind === 'resolve_file_conflict') {
			const decision = await routeCoreFileConflict(req.payload);
			await rpc.core_interaction_reply({
				requestId: req.requestId,
				ok: true,
				payload: decision
			});
			return;
		}
		if (req.kind === 'open_review_editor') {
			const reply = await routeCoreReviewEditor(req.payload);
			await rpc.core_interaction_reply({
				requestId: req.requestId,
				ok: true,
				payload: reply
			});
			return;
		}
		if (req.kind === 'show_preview') {
			return;
		}
		await rpc.core_interaction_reply({
			requestId: req.requestId,
			ok: false,
			payload: null,
			error: `Unsupported interaction kind '${req.kind}'`
		});
	} catch (e) {
		await rpc.core_interaction_reply({
			requestId: req.requestId,
			ok: false,
			payload: null,
			error: errMessage(e)
		});
	}
}

/**
 * Subscribe the Desktop WebView to `haruspex-core` delegate requests
 * (`core://external-tool-request` and `core://interaction-request`).
 * Safe to call multiple times; no-op outside real Tauri.
 */
export async function initWebviewExecutor(): Promise<void> {
	if (initialized || !isTauriRuntime() || (typeof window !== 'undefined' && '__e2e' in window)) {
		return;
	}
	initialized = true;
	const u1 = await listen<ExternalToolRequest>('core://external-tool-request', (ev) => {
		void handleExternalTool(ev.payload);
	});
	const u2 = await listen<InteractionRequest>('core://interaction-request', (ev) => {
		void handleInteraction(ev.payload);
	});
	unlistenFns = [u1, u2];
	// Re-announce the live Desktop WebView to HaruspexCore so recreating the
	// main window after closing to tray re-attaches external & interaction delegates.
	void invoke(IPC.core_attach_webview).catch(() => {});
}

export function disposeWebviewExecutor(): void {
	for (const fn of unlistenFns) fn();
	unlistenFns = [];
	initialized = false;
}
