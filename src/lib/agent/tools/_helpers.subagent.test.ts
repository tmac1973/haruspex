import { describe, it, expect, vi, beforeEach } from 'vitest';

const api = vi.hoisted(() => ({ chatCompletion: vi.fn() }));
vi.mock('#lib/api.ts', async (importOriginal) => ({
	messageText: (await importOriginal<typeof import('#lib/api.ts')>()).messageText,
	chatCompletion: api.chatCompletion
}));
const settings = vi.hoisted(() => ({ reasoning: vi.fn(() => ({ effort: 'none' })) }));
const descriptor = vi.hoisted(() => ({
	resolveBackendDescriptor: vi.fn(() => ({
		kind: 'x',
		contextSize: 32_768,
		reasoningMode: { kind: 'none' }
	}))
}));
vi.mock('#lib/inference/descriptor.ts', () => descriptor);
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({}),
		getSamplingParams: () => ({}),
		getChatTemplateKwargs: () => ({}),
		getOpenRouterReasoningParam: settings.reasoning
	})
);

import { runSubAgent } from './_helpers';

beforeEach(() => {
	api.chatCompletion.mockReset().mockResolvedValue({ content: 'findings' });
	descriptor.resolveBackendDescriptor.mockClear();
});

describe('runSubAgent', () => {
	it("runs on the calling turn's model, not the global one", async () => {
		// A chain on compute:3000 summarised every page it researched on the
		// model Settings pointed at, on another machine.
		const backend = { baseUrl: 'http://compute:3000', modelId: 'job-model' };
		expect(await runSubAgent([], 100, undefined, backend as never)).toBe('findings');
		expect(api.chatCompletion.mock.calls[0][0].backend).toBe(backend);
		expect(descriptor.resolveBackendDescriptor).toHaveBeenCalledWith(backend);
	});

	it('uses Settings when the turn has no override (chat)', async () => {
		await runSubAgent([], 100);
		expect(api.chatCompletion.mock.calls[0][0].backend).toBeUndefined();
		expect(descriptor.resolveBackendDescriptor).toHaveBeenCalledWith(undefined);
	});

	it('tells the model to stop thinking, and leaves room for one that will not', async () => {
		await runSubAgent([], 100);
		const [request] = api.chatCompletion.mock.calls[0];
		expect(request.reasoning).toEqual({ effort: 'none' });
		expect(request.max_tokens).toBe(4196);
	});

	it('leaves a model that must reason on its own default', async () => {
		settings.reasoning.mockReturnValueOnce({ effort: 'max' });
		await runSubAgent([], 100);
		expect(api.chatCompletion.mock.calls[0][0].reasoning).toBeUndefined();
	});

	it('makes its model call inside the slot it is handed', async () => {
		const order: string[] = [];
		api.chatCompletion.mockImplementation(async () => {
			order.push('call');
			return { content: 'findings' };
		});
		const runInSlot = async <T>(fn: () => Promise<T>): Promise<T> => {
			order.push('slot');
			return fn();
		};
		expect(await runSubAgent([], 100, undefined, undefined, runInSlot)).toBe('findings');
		expect(order).toEqual(['slot', 'call']);
	});
});
