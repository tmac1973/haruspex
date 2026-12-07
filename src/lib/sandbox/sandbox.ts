// Public surface for the Python sandbox.
// Executes via the host-side sandboxed `uv` Python runner in `haruspex-core`
// (`rpc.core_run_python` / `rpc.core_reset_python`) so Python works identically
// across Desktop, headless tray, and Remote Browser turns.

import { rpc } from '#lib/ipc/rpc.ts';
import type { Artifact, InstallPhase, ToolResult } from '#lib/sandbox/protocol.ts';
import { noteRunError } from '#lib/sandbox/availability.ts';
import { errMessage } from '#lib/utils/error.ts';

export interface RunOptions {
	timeoutMs?: number;
	onStatus?: (status: string, phase?: InstallPhase) => void;
	onInstall?: (pkg: string, phase: InstallPhase) => void;
	onOutput?: (chunk: string) => void;
	signal?: AbortSignal;
	replay?: boolean;
	workdir?: string | null;
	allowNetwork?: boolean;
}

function resolveTimeoutSecs(timeoutMs?: number): number | null {
	return typeof timeoutMs === 'number' && timeoutMs > 0
		? Math.max(1, Math.ceil(timeoutMs / 1000))
		: null;
}

function makeErrorResult(msg: string, started: number): ToolResult {
	return {
		stdout: '',
		stderr: msg,
		result: '',
		error: msg,
		artifacts: 0,
		artifactsList: [],
		notes: [],
		duration_ms: Date.now() - started
	};
}

export async function runPython(
	chatId: string,
	code: string,
	opts?: RunOptions
): Promise<ToolResult> {
	const started = Date.now();
	try {
		const res = await rpc.core_run_python({
			sessionId: chatId,
			code,
			workdir: opts?.workdir ?? null,
			timeoutSecs: resolveTimeoutSecs(opts?.timeoutMs),
			allowNetwork: opts?.allowNetwork ?? false
		});
		if (res.stdout && opts?.onOutput) opts.onOutput(res.stdout);
		const notes =
			res.createdFiles.length > 0 ? [`Created files: ${res.createdFiles.join(', ')}`] : [];
		const errText = res.stderr.trim() || `Python exited with code ${res.exitCode}`;
		if (!res.ok) noteRunError(errText);
		// The pictures the run saved (matplotlib's figures among them).
		const artifactsList: Artifact[] = (res.imageDataUrls ?? []).map((dataUrl) => ({
			kind: 'image',
			mime: /^data:([^;,]+)/.exec(dataUrl)?.[1] ?? 'image/png',
			dataUrl
		}));
		return {
			stdout: res.stdout,
			stderr: res.stderr,
			result: res.stdout.trim(),
			error: res.ok ? null : errText,
			artifacts: artifactsList.length,
			artifactsList,
			notes,
			duration_ms: Date.now() - started
		};
	} catch (e) {
		const message = errMessage(e);
		noteRunError(message);
		return makeErrorResult(message, started);
	}
}

export async function installPackage(
	chatId: string,
	packageName: string,
	opts?: RunOptions
): Promise<ToolResult> {
	return runPython(
		chatId,
		`import importlib.util\nassert importlib.util.find_spec(${JSON.stringify(packageName)}) is not None, "Package not preinstalled in sandbox venv"`,
		opts
	);
}

export async function listSandboxGlobals(chatId: string): Promise<string[]> {
	void chatId;
	return [];
}

export async function resetSandbox(chatId: string): Promise<void> {
	await rpc.core_reset_python({ sessionId: chatId });
}

export function cancelRun(chatId: string): void {
	void chatId;
}

/** The sandbox a job run's turns share, apart from every chat's. */
export function jobSandboxId(runId: number): string {
	return `job:${runId}`;
}

export function releaseSandbox(chatId: string): void {
	void rpc.core_reset_python({ sessionId: chatId }).catch(() => {});
}

export function hasLiveWorkerFor(chatId: string): boolean {
	void chatId;
	return false;
}

export function __setManagerForTesting(): void {
	// no-op
}

export type { Artifact, ToolResult };
