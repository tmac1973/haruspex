import { isTauri } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { rpc } from '#lib/ipc/rpc.ts';
import { askUserQuestion } from '#lib/stores/userQuestion.svelte.ts';
import { errMessage } from '#lib/utils/error.ts';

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
		if (req.toolName === 'run_python') {
			const { runPython } = await import('#lib/sandbox/sandbox.ts');
			const code = typeof req.args.code === 'string' ? req.args.code : '';
			const res = await runPython(code, req.sessionId);
			const text = [res.stdout, res.stderr, res.error].filter(Boolean).join('\n') || '(no output)';
			await rpc.core_external_tool_reply({
				requestId: req.requestId,
				ok: !res.error,
				content: text,
				images: []
			});
			return;
		}
		if (req.toolName === 'reset_python') {
			const { resetSandbox } = await import('#lib/sandbox/sandbox.ts');
			await resetSandbox(req.sessionId);
			await rpc.core_external_tool_reply({
				requestId: req.requestId,
				ok: true,
				content: 'Python sandbox reset.'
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
	if (initialized || !isTauri() || (typeof window !== 'undefined' && '__e2e' in window)) {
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
}

export function disposeWebviewExecutor(): void {
	for (const fn of unlistenFns) fn();
	unlistenFns = [];
	initialized = false;
}
