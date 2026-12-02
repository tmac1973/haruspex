import { describe, it, expect } from 'vitest';
import { checkEntries, checkOutcome, type EntryCheck } from './checkAll';

describe('checkOutcome', () => {
	it('is ok when the probe is', () => {
		expect(checkOutcome('a', { ok: true, detail: '' })).toBe('ok');
	});

	it('is gone when the server answered without the model', () => {
		expect(checkOutcome('a', { ok: false, detail: '', models: [{ name: 'b' }] })).toBe('gone');
		expect(checkOutcome('a', { ok: false, detail: '', models: [] })).toBe('gone');
	});

	it('is a problem when the server did not answer, or still has the model', () => {
		expect(checkOutcome('a', { ok: false, detail: "Can't reach box." })).toBe('problem');
		expect(checkOutcome('a', { ok: false, detail: 'stopped', models: [{ name: 'a' }] })).toBe(
			'problem'
		);
	});

	it('never calls a model with no name gone', () => {
		expect(checkOutcome(' ', { ok: false, detail: '', models: [] })).toBe('problem');
	});
});

describe('checkEntries', () => {
	const e = (id: string, url: string, model = id) => ({
		id,
		backend: 'llama-toolchest',
		url,
		keyId: null,
		model
	});

	it('asks one server one question at a time, and servers side by side', async () => {
		const running = new Map<string, number>();
		let most = 0;
		let together = 0;
		const seen: Record<string, EntryCheck> = {};
		await checkEntries(
			[e('a', 'http://x'), e('b', 'http://x'), e('c', 'http://y')],
			async (entry) => {
				const n = (running.get(entry.url) ?? 0) + 1;
				running.set(entry.url, n);
				most = Math.max(most, n);
				together = Math.max(
					together,
					[...running.values()].reduce((s, v) => s + v, 0)
				);
				await new Promise((r) => setTimeout(r, 5));
				running.set(entry.url, n - 1);
				return { ok: entry.id !== 'b', detail: entry.id, models: [] };
			},
			(entry, check) => (seen[entry.id] = check)
		);
		expect(most).toBe(1);
		expect(together).toBe(2);
		expect(seen).toEqual({
			a: { outcome: 'ok', detail: 'a' },
			b: { outcome: 'gone', detail: 'b' },
			c: { outcome: 'ok', detail: 'c' }
		});
	});

	it('takes a probe that throws as a problem', async () => {
		const seen: EntryCheck[] = [];
		await checkEntries(
			[e('a', 'http://x')],
			() => Promise.reject(new Error('boom')),
			(_, c) => seen.push(c)
		);
		expect(seen).toEqual([{ outcome: 'problem', detail: 'boom' }]);
	});
});
