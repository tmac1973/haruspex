import { describe, it, expect, beforeEach, vi } from 'vitest';
import type { GenerationSpend } from '#lib/ipc/gen/GenerationSpend.ts';

const mocks = vi.hoisted(() => ({
	get: vi.fn(),
	record: vi.fn(),
	adopt: vi.fn(),
	reset: vi.fn()
}));
vi.mock('#lib/ipc/rpc.ts', () => ({
	rpc: {
		generation_spend_get: mocks.get,
		generation_spend_record: mocks.record,
		generation_spend_adopt: mocks.adopt,
		generation_spend_reset: mocks.reset
	}
}));

import {
	generationSpend,
	loadGenerationSpend,
	recordSpend,
	resetGenerationSpend
} from './spend.svelte';

const KEY = 'haruspex.generation.spend';
const core = (over: Partial<GenerationSpend> = {}): GenerationSpend => ({
	usd: 0,
	pictures: 0,
	clips: 0,
	unpriced: 0,
	since: '2026-12-01T00:00:00.000Z',
	...over
});

beforeEach(() => {
	localStorage.clear();
	vi.clearAllMocks();
});

describe('generation spend', () => {
	it('shows the count core keeps', async () => {
		mocks.get.mockResolvedValue(core({ usd: 1.68, pictures: 2, clips: 1 }));
		await loadGenerationSpend();
		expect(mocks.adopt).not.toHaveBeenCalled();
		expect(generationSpend()).toMatchObject({ usd: 1.68, pictures: 2, clips: 1 });
	});

	it('hands the count the window kept to core once, cleaned', async () => {
		localStorage.setItem(
			KEY,
			'{"usd":"lots","pictures":-3,"clips":2,"since":"2026-01-01T00:00:00.000Z"}'
		);
		mocks.adopt.mockResolvedValue(core({ clips: 2 }));
		mocks.get.mockResolvedValue(core({ clips: 2 }));
		await loadGenerationSpend();
		expect(mocks.adopt).toHaveBeenCalledWith({
			spend: { usd: 0, pictures: 0, clips: 2, unpriced: 0, since: '2026-01-01T00:00:00.000Z' }
		});
		expect(localStorage.getItem(KEY)).toBeNull();
		await loadGenerationSpend();
		expect(mocks.adopt).toHaveBeenCalledTimes(1);
		expect(mocks.get).toHaveBeenCalledTimes(1);
	});

	it('drops a damaged old count without handing it over', async () => {
		localStorage.setItem(KEY, 'not json');
		mocks.get.mockResolvedValue(core());
		await loadGenerationSpend();
		expect(mocks.adopt).not.toHaveBeenCalled();
		expect(localStorage.getItem(KEY)).toBeNull();
	});

	it('adds what was made, a result with no price as null, and nothing made not at all', async () => {
		mocks.record.mockResolvedValue(core({ clips: 1, unpriced: 1 }));
		recordSpend('picture', 0, 5);
		recordSpend('clip', 1, null);
		recordSpend('picture', 1, Number.NaN);
		recordSpend('picture', 2, 0.08);
		expect(mocks.record.mock.calls.map((c: unknown[]) => c[0])).toEqual([
			{ what: 'clip', made: 1, usd: null },
			{ what: 'picture', made: 1, usd: null },
			{ what: 'picture', made: 2, usd: 0.08 }
		]);
		await vi.waitFor(() => expect(generationSpend().unpriced).toBe(1));
	});

	it('starts again on reset', async () => {
		mocks.reset.mockResolvedValue(core({ since: '2026-12-08T00:00:00.000Z' }));
		resetGenerationSpend();
		await vi.waitFor(() => expect(generationSpend().since).toBe('2026-12-08T00:00:00.000Z'));
	});
});
