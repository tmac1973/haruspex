import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const { isTauriMock, rpcMock } = vi.hoisted(() => ({
	isTauriMock: vi.fn(() => false),
	rpcMock: {
		inference_complete: vi.fn(),
		inference_stream_start: vi.fn(),
		inference_stream_cancel: vi.fn(async () => {})
	}
}));

vi.mock('@tauri-apps/api/core', async () => ({
	...(await import('#lib/testing/invoke.ts')).mockTauriCore(),
	isTauri: isTauriMock
}));

vi.mock('#lib/ipc/rpc.ts', () => ({
	rpc: rpcMock
}));

import {
	mapInferenceError,
	rpcChatCompleteAttempt,
	rpcChatStreamAttempt,
	shouldUseRustInference
} from './rpcTransport.ts';

describe('rpcTransport', () => {
	beforeEach(() => {
		vi.clearAllMocks();
		isTauriMock.mockReturnValue(false);
		delete (window as unknown as { __e2e?: unknown }).__e2e;
	});

	afterEach(() => {
		delete (window as unknown as { __e2e?: unknown }).__e2e;
	});

	it('enables Rust inference only in real Tauri (not Vitest or e2e-ui)', () => {
		expect(shouldUseRustInference()).toBe(false);
		isTauriMock.mockReturnValue(true);
		expect(shouldUseRustInference()).toBe(true);
		(window as unknown as { __e2e?: unknown }).__e2e = {};
		expect(shouldUseRustInference()).toBe(false);
	});

	it('maps all structured InferenceError variants accurately', () => {
		expect(mapInferenceError({ kind: 'cancelled', message: 'cancelled' })).toMatchObject({
			abort: true,
			retriable: false
		});
		expect(
			mapInferenceError({
				kind: 'contextOverflow',
				message: 'exceeds context',
				actual_tokens: 9000,
				limit_tokens: 8192
			})
		).toMatchObject({ abort: false, statusCode: 400, retriable: false });
		expect(
			mapInferenceError({ kind: 'rateLimited', message: 'slow down', retry_after_secs: 3 })
		).toMatchObject({ abort: false, statusCode: 429, retryAfterMs: 3000, retriable: true });
		expect(mapInferenceError({ kind: 'httpStatus', status: 503, message: 'down' })).toMatchObject({
			abort: false,
			statusCode: 503,
			retriable: true
		});
		expect(mapInferenceError({ kind: 'httpStatus', status: 404, message: 'nope' })).toMatchObject({
			abort: false,
			statusCode: 404,
			retriable: false
		});
		expect(mapInferenceError({ kind: 'network', message: 'reset' })).toMatchObject({
			abort: false,
			retriable: true
		});
		expect(mapInferenceError({ kind: 'missingApiKey', message: 'no key' })).toMatchObject({
			abort: false,
			statusCode: 401,
			retriable: false
		});
		expect(mapInferenceError({ kind: 'invalidResponse', message: 'bad json' })).toMatchObject({
			abort: false,
			retriable: false
		});
		expect(mapInferenceError({ kind: 'internal', message: 'a tool panicked' })).toEqual({
			abort: false,
			message: 'a tool panicked',
			retriable: false
		});
	});

	it('completes a non-streaming request via rpc.inference_complete and wires abort', async () => {
		const controller = new AbortController();
		rpcMock.inference_complete.mockImplementationOnce(async () => {
			controller.abort();
			return { choices: [{ message: { content: 'ok' } }] };
		});

		const res = await rpcChatCompleteAttempt({
			requestId: 'req-1',
			url: 'http://127.0.0.1:8765/v1/chat/completions',
			headers: { 'Content-Type': 'application/json' },
			body: { model: 'local', messages: [] },
			signal: controller.signal
		});

		expect(res).toEqual({ choices: [{ message: { content: 'ok' } }] });
		expect(rpcMock.inference_complete).toHaveBeenCalledWith(
			expect.objectContaining({ requestId: 'req-1', maxRetries: 0 })
		);
		expect(rpcMock.inference_stream_cancel).toHaveBeenCalledWith({ streamId: 'req-1' });
	});

	it('streams chunks in order via rpc.inference_stream_start', async () => {
		rpcMock.inference_stream_start.mockImplementationOnce(async (_args, onChunk) => {
			onChunk({ delta: { content: 'hel' }, finish_reason: null });
			onChunk({ delta: { content: 'lo' }, finish_reason: 'stop' });
		});

		const received = [];
		for await (const chunk of rpcChatStreamAttempt({
			requestId: 'stream-1',
			url: 'http://127.0.0.1:8765/v1/chat/completions',
			headers: {},
			body: { stream: true }
		})) {
			received.push(chunk);
		}

		expect(received).toHaveLength(2);
		expect(received[0].delta.content).toBe('hel');
		expect(received[1].finish_reason).toBe('stop');
		expect(rpcMock.inference_stream_cancel).not.toHaveBeenCalled();
	});

	it('cancels the Rust stream when consumer breaks early', async () => {
		rpcMock.inference_stream_start.mockImplementationOnce(async (_args, onChunk) => {
			onChunk({ delta: { content: 'first' }, finish_reason: null });
			onChunk({ delta: { content: 'second' }, finish_reason: 'stop' });
		});

		for await (const chunk of rpcChatStreamAttempt({
			requestId: 'stream-early',
			url: 'http://127.0.0.1:8765/v1/chat/completions',
			headers: {},
			body: { stream: true }
		})) {
			expect(chunk.delta.content).toBe('first');
			break;
		}

		expect(rpcMock.inference_stream_cancel).toHaveBeenCalledWith({ streamId: 'stream-early' });
	});
});
