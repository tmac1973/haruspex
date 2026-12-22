import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { FoundToolchest } from '#lib/toolchest/detect.ts';

const found = vi.hoisted(() => ({ value: null as FoundToolchest | null }));
vi.mock('#lib/toolchest/detect.ts', () => ({ inferenceToolchest: () => found.value }));
vi.mock('#lib/agent/jobs/types/availability.svelte.ts', () => ({
	invalidateTypeAvailability: vi.fn()
}));

import { invalidateTypeAvailability } from '#lib/agent/jobs/types/availability.svelte.ts';
import { ModelList, probeAndSave, type ModelListOps } from './modelList.svelte.ts';

interface Row {
	id: string;
	url: string;
	backend: 'server' | 'here';
}

let saved: Row[];

function opsFor(over: Partial<ModelListOps<Row>> = {}): ModelListOps<Row> {
	return {
		all: () => saved.map((r) => ({ ...r })),
		label: (e) => (e.backend === 'here' ? 'Bundled' : 'Server'),
		add: (tc) => {
			const id = `r${saved.length + 1}`;
			saved.push({ id, url: tc?.baseUrl ?? '', backend: 'server' });
			return id;
		},
		probe: () => Promise.resolve({ ok: true, detail: '' }),
		remove: (e) => (saved = saved.filter((r) => r.id !== e.id)),
		...over
	};
}

beforeEach(() => {
	saved = [{ id: 'a', url: 'http://gpu.lan:8080/', backend: 'server' }];
	found.value = null;
	vi.mocked(invalidateTypeAvailability).mockClear();
});

describe('ModelList', () => {
	it('names where a row runs', () => {
		const list = new ModelList(opsFor({ onServer: (e) => e.backend === 'server' }));
		expect(list.place(saved[0])).toBe('Server on gpu.lan:8080');
		expect(list.place({ id: 'b', url: '  ', backend: 'server' })).toBe('Server on no address');
		expect(list.place({ id: 'c', url: 'http://x', backend: 'here' })).toBe('Bundled');
	});

	it('adds on the inference toolchest, opens the new row, and tells the job types', () => {
		found.value = { baseUrl: 'http://box:3000', apiKeyId: 'k1' } as FoundToolchest;
		const list = new ModelList(opsFor({ jobTypes: true }));
		list.add();
		expect(list.openId).toBe('r2');
		expect(list.entries.map((e) => e.url)).toEqual(['http://gpu.lan:8080/', 'http://box:3000']);
		expect(invalidateTypeAvailability).toHaveBeenCalledOnce();
	});

	it('leaves the job types alone when the list does not affect them', () => {
		const list = new ModelList(opsFor());
		list.add();
		list.remove(list.entries[0]);
		expect(invalidateTypeAvailability).not.toHaveBeenCalled();
	});

	it('reads the list again only when a probe answers', async () => {
		let ok = false;
		const list = new ModelList(
			opsFor({ probe: () => Promise.resolve({ ok, detail: ok ? '' : 'down' }) })
		);
		saved.push({ id: 'b', url: '', backend: 'server' });
		expect(await list.check(list.entries[0])).toEqual({ ok: false, detail: 'down' });
		expect(list.entries).toHaveLength(1);
		ok = true;
		await list.check(list.entries[0]);
		expect(list.entries).toHaveLength(2);
	});

	it('closes the editor of the row it removes, and only that one', () => {
		saved.push({ id: 'b', url: '', backend: 'server' });
		const list = new ModelList(opsFor({ jobTypes: true }));
		list.openId = 'b';
		list.remove(list.entries[0]);
		expect(list.openId).toBe('b');
		list.remove(list.entries[0]);
		expect(list.openId).toBeNull();
		expect(list.entries).toEqual([]);
		expect(invalidateTypeAvailability).toHaveBeenCalledTimes(2);
	});
});

describe('probeAndSave', () => {
	it('saves what an answering backend can do', async () => {
		const save = vi.fn();
		const backend = {
			probe: () => Promise.resolve({ ok: true, detail: 'fine' }),
			capabilities: () => Promise.resolve({ big: true })
		};
		expect(await probeAndSave(backend, 'X', save)).toEqual({ ok: true, detail: 'fine' });
		expect(save).toHaveBeenCalledWith({ big: true });
	});

	it('saves nothing when the backend does not answer', async () => {
		const save = vi.fn();
		const backend = {
			probe: () => Promise.resolve({ ok: false, detail: 'down' }),
			capabilities: () => Promise.resolve({})
		};
		expect(await probeAndSave(backend, 'X', save)).toEqual({ ok: false, detail: 'down' });
		expect(save).not.toHaveBeenCalled();
	});

	it('says when this build has no such backend', async () => {
		expect(await probeAndSave(null, 'ComfyUI', vi.fn())).toEqual({
			ok: false,
			detail: "ComfyUI isn't in this build."
		});
	});
});
