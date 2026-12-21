import { isTauri } from '@tauri-apps/api/core';
import { rpc } from '#lib/ipc/rpc.ts';
import type { InferenceError } from '#lib/ipc/gen/InferenceError.ts';
import type { StreamChunk as RpcStreamChunk } from '#lib/ipc/gen/StreamChunk.ts';
import type { Wire } from '#lib/ipc/gen/Wire.ts';
import { errMessage, isAbortError } from '#lib/utils/error.ts';

export interface MappedInferenceFailure {
	abort: boolean;
	statusCode?: number;
	message: string;
	retryAfterMs?: number;
	retriable: boolean;
}

export interface RpcChatParams {
	requestId: string;
	url: string;
	headers: Record<string, string>;
	body: Record<string, unknown>;
	model?: string;
	/** The protocol the server speaks; omitted means OpenAI chat completions. */
	wire?: Wire;
	signal?: AbortSignal;
}

/**
 * Use the Rust `haruspex-core` inference transport when running inside the
 * real Tauri desktop app. Browser `e2e-ui` (Playwright + `window.__e2e`) and
 * Vitest unit tests stay on `fetch()` so their HTTP mocks continue working.
 */
export function shouldUseRustInference(): boolean {
	if (typeof window !== 'undefined' && '__e2e' in window) return false;
	return isTauri();
}

function asInferenceError(err: unknown): InferenceError | null {
	if (err && typeof err === 'object' && typeof (err as { kind?: unknown }).kind === 'string') {
		return err as InferenceError;
	}
	if (typeof err === 'string' && err.startsWith('{')) {
		try {
			const parsed = JSON.parse(err) as { kind?: unknown };
			if (typeof parsed.kind === 'string') return parsed as InferenceError;
		} catch {
			return null;
		}
	}
	return null;
}

export function mapInferenceError(err: unknown): MappedInferenceFailure {
	if (isAbortError(err)) {
		return { abort: true, message: 'Aborted', retriable: false };
	}
	const structured = asInferenceError(err);
	if (!structured) {
		return { abort: false, message: errMessage(err), retriable: false };
	}
	switch (structured.kind) {
		case 'cancelled':
			return { abort: true, message: structured.message || 'Aborted', retriable: false };
		case 'contextOverflow':
			return {
				abort: false,
				statusCode: 400,
				message: `Server error: ${structured.message}`,
				retriable: false
			};
		case 'rateLimited':
			return {
				abort: false,
				statusCode: 429,
				message: `Server error: ${structured.message}`,
				retryAfterMs:
					structured.retry_after_secs != null ? structured.retry_after_secs * 1000 : undefined,
				retriable: true
			};
		case 'httpStatus':
			return {
				abort: false,
				statusCode: structured.status,
				message: `Server error: ${structured.message}`,
				retriable:
					structured.status >= 500 || structured.status === 408 || structured.status === 429
			};
		case 'network':
			return {
				abort: false,
				message: 'Failed to connect to the AI model. Is it still loading?',
				retriable: true
			};
		case 'missingApiKey':
			return {
				abort: false,
				statusCode: 401,
				message: structured.message,
				retriable: false
			};
		case 'invalidResponse':
		case 'internal':
			return { abort: false, message: structured.message, retriable: false };
	}
}

function bindAbortCancel(id: string, signal?: AbortSignal): () => void {
	if (!signal) return () => {};
	const onAbort = () => {
		void rpc.inference_stream_cancel({ streamId: id }).catch(() => {});
	};
	signal.addEventListener('abort', onAbort, { once: true });
	return () => signal.removeEventListener('abort', onAbort);
}

/**
 * Single non-streaming attempt over Tauri IPC (`inference_complete`).
 * Retries are disabled on the Rust side (`maxRetries: 0`) so `api.ts` retains
 * single-owner control over transient backoff, pinned-provider 429 waits, and
 * 400 image-limit retries.
 */
export async function rpcChatCompleteAttempt(params: RpcChatParams): Promise<unknown> {
	if (params.signal?.aborted) {
		throw new DOMException('Aborted', 'AbortError');
	}
	const unbind = bindAbortCancel(params.requestId, params.signal);
	try {
		return await rpc.inference_complete({
			requestId: params.requestId,
			url: params.url,
			headers: params.headers,
			body: params.body,
			model: params.model ?? null,
			maxRetries: 0,
			wire: params.wire ?? null
		});
	} finally {
		unbind();
	}
}

/**
 * Single streaming attempt over Tauri IPC (`inference_stream_start`).
 * Bridges push-based `Channel<StreamChunk>` callbacks into an async generator
 * and cancels the Rust task if the signal fires or the consumer exits early.
 */
export async function* rpcChatStreamAttempt(params: RpcChatParams): AsyncGenerator<RpcStreamChunk> {
	if (params.signal?.aborted) {
		throw new DOMException('Aborted', 'AbortError');
	}
	const queue: RpcStreamChunk[] = [];
	let done = false;
	let streamErr: unknown = null;
	let hasErr = false;
	let wake: (() => void) | null = null;
	const notify = () => {
		const fn = wake;
		wake = null;
		fn?.();
	};

	const unbind = bindAbortCancel(params.requestId, params.signal);
	const rpcPromise = rpc
		.inference_stream_start(
			{
				streamId: params.requestId,
				url: params.url,
				headers: params.headers,
				body: params.body,
				model: params.model ?? null,
				maxRetries: 0,
				wire: params.wire ?? null
			},
			(chunk) => {
				queue.push(chunk);
				notify();
			}
		)
		.then(
			() => {
				done = true;
				notify();
			},
			(err) => {
				streamErr = err;
				hasErr = true;
				done = true;
				notify();
			}
		);

	let completedNormally = false;
	try {
		while (true) {
			while (queue.length > 0) {
				yield queue.shift()!;
			}
			if (done) break;
			await new Promise<void>((resolve) => {
				wake = resolve;
			});
		}
		if (hasErr) throw streamErr;
		completedNormally = true;
	} finally {
		unbind();
		if (!completedNormally) {
			void rpc.inference_stream_cancel({ streamId: params.requestId }).catch(() => {});
		}
		void rpcPromise.catch(() => {});
	}
}
