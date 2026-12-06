import type { ChatMessage } from '#lib/api.ts';
import type { SearchStep } from '#lib/agent/turnTypes.ts';
import { logDebug, privateTextForLog } from '#lib/debugLog.ts';
import { getSettings } from '#lib/stores/settings.ts';
import { getActiveConversationId } from '#lib/stores/session.svelte.ts';
import { approveChatSandbox } from '#lib/stores/sandboxApproval.svelte.ts';
import { errMessage } from '#lib/utils/error.ts';
import { formatSandboxResult } from '#lib/sandbox/formatResult.ts';
import {
	runPython,
	installPackage,
	resetSandbox,
	hasLiveWorkerFor,
	cancelRun
} from '#lib/sandbox/sandbox.ts';
import { setSandboxRunControls } from '#lib/sandbox/runControls.ts';
import { getActiveConversation, getConversations } from '#lib/stores/chat/state.svelte.ts';

const SESSION_REPLAY_CAP = 50;

interface SandboxCallToReplay {
	name: 'run_python' | 'install_package' | 'reset_python';
	args: { code?: string; package?: string };
}

const SANDBOX_TOOLS = new Set(['run_python', 'install_package', 'reset_python']);

/** Re-run a prior `run_python` step in the active conversation in place. */
export async function rerunSandboxStep(stepId: string): Promise<void> {
	const conv = getActiveConversation();
	if (!conv) return;
	const step = conv.searchSteps.find((s) => s.id === stepId);
	if (!step || step.toolName !== 'run_python') return;
	const code = step.args?.code;
	if (typeof code !== 'string' || !code.trim()) return;
	if (!getSettings().sandboxEnabled) {
		conv.searchSteps = conv.searchSteps.map((s) =>
			s.id === stepId
				? {
						...s,
						result: 'Python sandbox is disabled. Enable it in Settings → Chat to run code.'
					}
				: s
		);
		return;
	}
	conv.searchSteps = conv.searchSteps.map((s) =>
		s.id === stepId ? { ...s, status: 'running' as const, result: undefined, artifacts: [] } : s
	);
	try {
		const timeoutMs = Math.round((getSettings().sandboxTimeoutSeconds ?? 60) * 1000);
		const r = await runPython(conv.id, code, { timeoutMs });
		const formatted = formatSandboxResult(r);
		conv.searchSteps = conv.searchSteps.map((s) =>
			s.id === stepId
				? { ...s, status: 'done' as const, result: formatted, artifacts: r.artifactsList }
				: s
		);
	} catch (e) {
		const msg = errMessage(e);
		conv.searchSteps = conv.searchSteps.map((s) =>
			s.id === stepId
				? { ...s, status: 'done' as const, result: `Error: ${msg}`, artifacts: [] }
				: s
		);
	}
}

/** Cancel the active chat's in-flight `run_python` worker run. */
export function cancelActiveSandboxRun(): void {
	const id = getActiveConversationId();
	if (id) cancelRun(id);
}

setSandboxRunControls({
	rerun: (stepId) => void rerunSandboxStep(stepId),
	cancel: cancelActiveSandboxRun
});

function stepNeverRan(step: SearchStep): boolean {
	if (step.lintIssues?.length) return true;
	const result = step.result ?? '';
	return (
		result.startsWith('Lint failed before running') || result.includes('User denied code execution')
	);
}

function collectFromToolCalls(msg: ChatMessage, out: SandboxCallToReplay[]): void {
	if (msg.role !== 'assistant' || !msg.tool_calls) return;
	for (const call of msg.tool_calls) {
		const name = call.function?.name;
		if (name !== 'run_python' && name !== 'install_package' && name !== 'reset_python') continue;
		try {
			const args = JSON.parse(call.function.arguments ?? '{}') as {
				code?: string;
				package?: string;
			};
			out.push({ name, args });
		} catch {
			// skip malformed JSON args
		}
	}
}

function collectSandboxCalls(
	messages: ChatMessage[],
	messageSteps: Record<number, SearchStep[]>
): SandboxCallToReplay[] {
	const out: SandboxCallToReplay[] = [];
	for (const [i, msg] of messages.entries()) {
		const steps = messageSteps[i];
		if (steps?.length) {
			for (const step of steps) {
				if (!SANDBOX_TOOLS.has(step.toolName) || step.status !== 'done') continue;
				if (stepNeverRan(step)) continue;
				const args = (step.args ?? {}) as { code?: string; package?: string };
				out.push({ name: step.toolName as SandboxCallToReplay['name'], args });
			}
			continue;
		}
		collectFromToolCalls(msg, out);
	}
	return out;
}

function isLongRunningLaunch(code: string): boolean {
	return /\b(asyncio\.ensure_future|asyncio\.create_task|haruspex\.spawn)\b/.test(code);
}

async function replaySandboxCall(chatId: string, call: SandboxCallToReplay): Promise<void> {
	if (call.name === 'install_package' && call.args.package) {
		await installPackage(chatId, call.args.package);
	} else if (call.name === 'run_python' && call.args.code) {
		if (isLongRunningLaunch(call.args.code)) {
			logDebug('sandbox', 'session restore: skipping long-running launch', {
				preview: privateTextForLog(call.args.code)
			});
			return;
		}
		await runPython(chatId, call.args.code, { replay: true });
	} else if (call.name === 'reset_python') {
		await resetSandbox(chatId);
	}
}

/** Replay prior sandbox tool calls against a fresh worker when reopening a chat. */
export async function restoreSandboxSession(id: string): Promise<void> {
	const conv = getConversations().find((c) => c.id === id);
	if (!conv || !getSettings().sandboxEnabled) return;
	if (hasLiveWorkerFor(id)) {
		logDebug('sandbox', 'session restore skipped — worker still live', { chatId: id });
		return;
	}
	const calls = collectSandboxCalls(conv.messages, conv.messageSteps);
	if (calls.length === 0) return;
	if (calls.length > SESSION_REPLAY_CAP) {
		conv.sessionRestoreSkipped = true;
		logDebug('sandbox', 'session restore skipped — too many prior calls', {
			chatId: id,
			callCount: calls.length,
			cap: SESSION_REPLAY_CAP
		});
		return;
	}
	conv.isRestoringSession = true;
	conv.sessionRestoreSkipped = false;
	logDebug('sandbox', 'session restore start', { chatId: id, callCount: calls.length });
	try {
		for (const call of calls) {
			if (getActiveConversationId() !== id) {
				logDebug('sandbox', 'session restore aborted — chat switched', { fromChatId: id });
				return;
			}
			try {
				await replaySandboxCall(id, call);
			} catch (err) {
				logDebug('sandbox', `session restore: ${call.name} failed (skipping)`, {
					error: errMessage(err)
				});
			}
		}
		approveChatSandbox(conv.id);
		logDebug('sandbox', 'session restore complete', { chatId: id });
	} finally {
		conv.isRestoringSession = false;
	}
}
