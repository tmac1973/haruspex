/**
 * Shared mock seams for agent-loop tests (`loop.test.ts`, `contextEvents.test.ts`,
 * `steering.test.ts`, `streamToolRounds.test.ts`).
 *
 * Keeps the real `ApiError`, `ResponseCutOffError`, `messageText`, and
 * `isRetriableStatus` from `#lib/api.ts` so test error classes can never drift
 * from production, while faking the network calls (`chatCompletion`,
 * `chatCompletionStream`, `abortableDelay`), tool dispatch, and settings.
 */

import { vi } from 'vitest';
import { mockSettingsModule } from '#lib/testing/settings.ts';

export function createLoopApiMocks() {
	return {
		chatCompletion: vi.fn(),
		chatCompletionStream: vi.fn(),
		abortableDelay: vi.fn(async () => {})
	};
}

export type LoopApiMocks = ReturnType<typeof createLoopApiMocks>;

export function createLoopToolsMocks() {
	return {
		executeTool: vi.fn(),
		getToolSchemas: vi.fn(),
		coerceCallArguments: vi.fn((_name: string, args: Record<string, unknown>) => args)
	};
}

export type LoopToolsMocks = ReturnType<typeof createLoopToolsMocks>;

export async function mockLoopApi(
	importOriginal: <T = unknown>() => Promise<T>,
	api: LoopApiMocks
) {
	const { ApiError, ResponseCutOffError, messageText, isRetriableStatus } =
		await importOriginal<typeof import('#lib/api.ts')>();
	return {
		ApiError,
		ResponseCutOffError,
		messageText,
		isRetriableStatus,
		abortableDelay: api.abortableDelay,
		chatCompletion: api.chatCompletion,
		chatCompletionStream: api.chatCompletionStream
	};
}

export async function mockLoopSettings(
	importOriginal: <T = unknown>() => Promise<T>,
	overrides: Record<string, unknown> = {}
) {
	return mockSettingsModule(importOriginal, {
		getChatTemplateKwargs: vi.fn(() => ({ enable_thinking: true })),
		getSamplingParams: vi.fn(() => ({
			temperature: 0.6,
			top_p: 0.95,
			top_k: 20,
			min_p: 0.0,
			presence_penalty: 1.0
		})),
		getOpenRouterReasoningParam: vi.fn(() => null),
		getSettings: vi.fn(() => ({
			contextSize: 32768,
			inferenceBackend: { mode: 'local' as const }
		})),
		getActiveLocalModelFilename: vi.fn(() => ''),
		getApiKeyValue: vi.fn(() => undefined),
		hasEnabledEmailAccount: vi.fn(() => false),
		hasEnabledCalendarAccount: vi.fn(() => false),
		hasEnabledContactsAccount: vi.fn(() => false),
		...overrides
	});
}
