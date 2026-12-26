import { invoke } from '@tauri-apps/api/core';
import type { UnlistenFn } from '@tauri-apps/api/event';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import {
	executeTool,
	type PendingImage,
	type ToolContext,
	type ToolExecOutput
} from '#lib/agent/tools/index.ts';
import { isToolErrorResult } from '#lib/agent/tools/_toolResult.ts';
import type { CoreExternalToolReplyArgs } from '#lib/ipc/gen/CoreExternalToolReplyArgs.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import {
	routeCoreApproval,
	routeCoreCheckpoint,
	routeCoreFileConflict,
	routeCoreReviewEditor
} from '#lib/delegates/approvalRouter.ts';
import { subtaskParent } from '#lib/code/subtask.ts';
import { hostedTurnContext, type HostedTurnContext } from '#lib/delegates/hostedTools.ts';
import { getWorkingDirFor } from '#lib/stores/session.svelte.ts';
import { askUserQuestion } from '#lib/stores/userQuestion.svelte.ts';
import { coreAnswerText, coreQuestionRequest } from '#lib/delegates/userQuestionReply.ts';
import { recordExternalStepArtifacts } from '#lib/stores/chat/coreStepArtifacts.ts';
import { errMessage } from '#lib/utils/error.ts';
import { listenForJudgements } from '#lib/sandbox/windowJudge.ts';

/**
 * The argument core puts the turn's working folder under, for a turn this
 * window did not start (`FORWARDED_WORKDIR_ARG` in haruspex-core's
 * `tools/registry.rs`). Taken back out before the tool sees its arguments.
 */
const FORWARDED_WORKDIR_ARG = '__haruspex_workdir';

/**
 * The argument core puts the turn's attachments under (`FORWARDED_ATTACHED_ARG`):
 * `{ images: [data URL…], audio: [hash…] }`, what "attached" names in an image
 * or music tool. Absent when the message has none.
 */
const FORWARDED_ATTACHED_ARG = '__haruspex_attached';

interface Attached {
	userImages?: string[];
	userAudio?: string[];
}

/** The attachments core forwarded, keeping only lists of strings. */
function forwardedAttached(value: unknown): Attached {
	if (!value || typeof value !== 'object') return {};
	const strings = (v: unknown) =>
		Array.isArray(v) && v.every((s) => typeof s === 'string') && v.length > 0
			? (v as string[])
			: undefined;
	const { images, audio } = value as Record<string, unknown>;
	const out: Attached = {};
	const userImages = strings(images);
	const userAudio = strings(audio);
	if (userImages) out.userImages = userImages;
	if (userAudio) out.userAudio = userAudio;
	return out;
}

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

/** Tool calls running here, so core can stop one (`core://external-tool-cancel`). */
const running = new Map<string, AbortController>();

/**
 * Prompts on screen here for core, so core can take one down
 * (`core://interaction-cancel`): the turn that asked has stopped, and an
 * answer would go nowhere.
 */
const asking = new Map<string, AbortController>();

/**
 * What a tool runs with when this window did not start the turn: a remote
 * turn or a job using the document builders or the media tools. The folder
 * and the attachments are the ones core names, and nobody is known to be at this window's dialogs
 * beyond what those tools already assume.
 */
function unboundContext(
	sessionId: string,
	workdir: string | null,
	attached: Attached
): HostedTurnContext {
	return {
		...attached,
		workingDir: workdir ?? getWorkingDirFor(sessionId),
		conversationId: sessionId,
		// A job run's turn (`job-<job>-run-<run>`): what it writes is the run's.
		jobRunId: jobRunOf(sessionId),
		deepResearch: false,
		filesWrittenThisTurn: new Set(),
		shellMode: false,
		codeMode: false,
		codeAutoApprove: false,
		interactive: true
	};
}

/** The run id in a job turn's session id, as core forms it. */
export function jobRunOf(sessionId: string): number | undefined {
	const m = /^job-\d+-run-(\d+)$/.exec(sessionId);
	return m ? Number(m[1]) : undefined;
}

/** The step's picture: what the tool made for the user to see. */
function stepImages(out: ToolExecOutput): string[] {
	return out.thumbDataUrl ? [out.thumbDataUrl] : [];
}

/** What the tool handed the model to look at (`ToolContext.pendingImages`). */
function modelImages(pending: PendingImage[]): { label: string; dataUrl: string }[] {
	return pending.map((p) => ({ label: p.path, dataUrl: p.dataUrl }));
}

type StepArtifact = NonNullable<ToolExecOutput['artifacts']>[number];

/** A background task's card, apart from the step's other artifacts. */
export function splitTaskArtifact(artifacts: StepArtifact[]): {
	task: { taskId: string; label: string } | null;
	rest: StepArtifact[];
} {
	let task: { taskId: string; label: string } | null = null;
	const rest: StepArtifact[] = [];
	for (const a of artifacts) {
		if (!task && (a.kind === 'task' || a.kind === 'videoTask')) {
			task = { taskId: a.taskId, label: a.label };
		} else {
			rest.push(a);
		}
	}
	return { task, rest };
}

/** Run the tool core asked for and say what to send back. */
async function runExternalTool(
	req: ExternalToolRequest,
	signal: AbortSignal
): Promise<Omit<CoreExternalToolReplyArgs, 'requestId'>> {
	let stopTurn = false;
	try {
		const {
			[FORWARDED_WORKDIR_ARG]: forwarded,
			[FORWARDED_ATTACHED_ARG]: attached,
			...args
		} = req.args;
		const workdir = typeof forwarded === 'string' && forwarded ? forwarded : null;
		const pendingImages: PendingImage[] = [];
		const ctx: ToolContext = {
			...(hostedTurnContext(req.sessionId) ??
				unboundContext(req.sessionId, workdir, forwardedAttached(attached))),
			// A subtask asks as its parent, whose user answers.
			turnSessionId: subtaskParent(req.sessionId) ?? req.sessionId,
			pendingImages,
			signal,
			// Core puts it on the step, in every client following the turn.
			onProgress: (line) => {
				void rpc.core_external_tool_progress({ requestId: req.requestId, line }).catch(() => {});
			},
			stopTurn: () => {
				stopTurn = true;
			}
		};
		const out = await executeTool(req.toolName, args, ctx);
		// A background task's card goes to core, which puts it on the step
		// for every client and saves it; the rest stay for this window.
		const { task, rest } = splitTaskArtifact(out.artifacts ?? []);
		if (rest.length > 0) recordExternalStepArtifacts(req.toolName, rest);
		return {
			ok: !isToolErrorResult(out.result),
			content: out.result,
			images: stepImages(out),
			modelImages: modelImages(pendingImages),
			...(task ? { task } : {})
		};
	} catch (e) {
		return { ok: false, content: errMessage(e), ...(stopTurn ? { stopTurn } : {}) };
	}
}

async function handleExternalTool(req: ExternalToolRequest): Promise<void> {
	const abort = new AbortController();
	running.set(req.requestId, abort);
	try {
		const reply = await runExternalTool(req, abort.signal);
		await rpc.core_external_tool_reply({ requestId: req.requestId, ...reply });
	} catch (e) {
		// Core is left to its own timeout or the turn's Stop: there is no
		// other way to tell it.
		console.warn(`core: the result of ${req.toolName} could not be sent back:`, errMessage(e));
	} finally {
		running.delete(req.requestId);
	}
}

/** Ask the user what core asked, and return what to send back. */
async function answerInteraction(req: InteractionRequest, signal: AbortSignal): Promise<unknown> {
	if (req.kind === 'ask_user') {
		const answer = await askUserQuestion(coreQuestionRequest(req.payload), signal);
		return { answer: coreAnswerText(answer) };
	}
	if (req.kind === 'request_approval') return routeCoreApproval(req.payload, signal);
	if (req.kind === 'request_checkpoint') return routeCoreCheckpoint(req.payload, signal);
	if (req.kind === 'resolve_file_conflict') return routeCoreFileConflict(req.payload, signal);
	if (req.kind === 'open_review_editor') return routeCoreReviewEditor(req.payload, signal);
	throw new Error(`Unsupported interaction kind '${req.kind}'`);
}

async function handleInteraction(req: InteractionRequest): Promise<void> {
	const abort = new AbortController();
	asking.set(req.requestId, abort);
	try {
		const payload = await answerInteraction(req, abort.signal);
		// Core withdrew it: it is not waiting, and has no use for an answer.
		if (abort.signal.aborted) return;
		await rpc.core_interaction_reply({ requestId: req.requestId, ok: true, payload });
	} catch (e) {
		if (abort.signal.aborted) return;
		await rpc.core_interaction_reply({
			requestId: req.requestId,
			ok: false,
			payload: null,
			error: errMessage(e)
		});
	} finally {
		asking.delete(req.requestId);
	}
}

/**
 * Subscribe this window to `haruspex-core` delegate requests
 * (`core://external-tool-request` and `core://interaction-request`), then
 * tell core it is here. Safe to call multiple times; no-op outside real Tauri.
 */
export async function initWebviewExecutor(): Promise<void> {
	if (initialized || !isTauriRuntime() || (typeof window !== 'undefined' && '__e2e' in window)) {
		return;
	}
	initialized = true;
	// On this window, not the global `listen`: core sends each request to one
	// window (`emit_to`), which a global listener never receives, and a
	// broadcast would run the tool once in every open window.
	const here = getCurrentWebviewWindow();
	unlistenFns = await Promise.all([
		here.listen<ExternalToolRequest>('core://external-tool-request', (ev) => {
			void handleExternalTool(ev.payload);
		}),
		here.listen<{ requestId: string }>('core://external-tool-cancel', (ev) => {
			running.get(ev.payload.requestId)?.abort();
		}),
		here.listen<InteractionRequest>('core://interaction-request', (ev) => {
			void handleInteraction(ev.payload);
		}),
		here.listen<{ requestId: string }>('core://interaction-cancel', (ev) => {
			asking.get(ev.payload.requestId)?.abort();
		}),
		// The main window judges the 3D models job's models too.
		listenForJudgements()
	]).then((fns) => fns.flat());
	// Only now, with the listeners up: core attaches this window's delegates
	// on this call, and a request sent before anything listened would wait
	// out its whole timeout. It matters after the main window is closed to
	// the tray and opened again, which detaches them.
	await invoke('core_attach_webview').catch((e: unknown) =>
		console.warn('core: this window could not attach its tool delegates:', errMessage(e))
	);
}

export function disposeWebviewExecutor(): void {
	for (const fn of unlistenFns) fn();
	unlistenFns = [];
	for (const abort of running.values()) abort.abort();
	running.clear();
	for (const abort of asking.values()) abort.abort();
	asking.clear();
	initialized = false;
}
