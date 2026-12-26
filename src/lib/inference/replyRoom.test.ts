import { describe, it, expect } from 'vitest';
import type { ChatMessage } from '#lib/api.ts';
import type { BackendDescriptor, EffortCaps } from '#lib/inference/descriptor.ts';
import { replyRoom } from './replyRoom';

const messages: ChatMessage[] = [{ role: 'user', content: 'Describe this frame.' }];

function model(over: Partial<BackendDescriptor>): BackendDescriptor {
	return {
		kind: 'remote',
		contextSize: 32_768,
		calibrationKey: 'reply-room-test',
		reasoningMode: { kind: 'none' },
		reasoningSupported: false,
		reasoningEffort: null,
		...over
	} as BackendDescriptor;
}

const levels = (...l: string[]): EffortCaps => ({
	transport: 'template-kwarg',
	kwarg: 'reasoning_effort',
	levels: l,
	modelDefault: null,
	mandatory: false
});

const router = (...l: string[]): Partial<BackendDescriptor> => ({
	reasoningMode: { kind: 'openrouter-effort', effort: 'high', mandatory: false },
	reasoningSupported: true,
	reasoningEffort: { ...levels(...l), transport: 'openrouter', kwarg: null }
});

describe('replyRoom', () => {
	it('keeps a short limit for a model that stops thinking when told', () => {
		const stops = [
			model({ kind: 'local', reasoningMode: { kind: 'template-kwarg', kwarg: 'enable_thinking' } }),
			model({ kind: 'openrouter', ...router('none', 'high') }),
			model({ reasoningSupported: true, reasoningEffort: levels('none', 'high') })
		];
		for (const d of stops) expect(replyRoom(d, 80, messages)).toBe(80);
	});

	it('leaves room to think for one that may not', () => {
		const thinks = [
			model({}),
			model({ reasoningSupported: true, reasoningEffort: levels('low', 'high') }),
			model({ kind: 'openrouter', ...router('low', 'high') }),
			model({ kind: 'anthropic', ...router('low', 'high') })
		];
		for (const d of thinks) expect(replyRoom(d, 80, messages)).toBe(4176);
	});

	it('takes no more than the prompt leaves of a small window', () => {
		const long: ChatMessage[] = [{ role: 'user', content: 'word '.repeat(1200) }];
		const room = replyRoom(model({ contextSize: 4096 }), 80, long);
		expect(room).toBeGreaterThan(80);
		expect(room).toBeLessThan(4096 - 1200);
		// A prompt that fills it leaves the short limit, as before.
		expect(replyRoom(model({ contextSize: 1024 }), 80, long)).toBe(80);
	});
});
