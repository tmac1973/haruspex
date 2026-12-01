import { describe, expect, it } from 'vitest';
import type { GenerationEntry } from '#lib/generation/entry.ts';
import { createGenerationEntryStore } from '#lib/generation/entryStore.ts';

type Kind = 'alpha' | 'beta';
interface Caps {
	ready: boolean;
}

function makeHarness() {
	let backing: unknown = [];
	const store = createGenerationEntryStore<Kind, Caps>({
		read: () => backing,
		write: (list) => {
			backing = list;
		},
		defaultName: (e) => (e.model ? e.model : e.backend)
	});
	return {
		store,
		setRaw: (v: unknown) => {
			backing = v;
		}
	};
}

describe('createGenerationEntryStore', () => {
	it('treats non-array backing storage as empty', () => {
		const { store, setRaw } = makeHarness();
		setRaw(null);
		expect(store.all()).toEqual([]);
		expect(store.enabled()).toEqual([]);
		expect(store.first()).toBeNull();
	});

	it('adds entries with unique names, updates, renames, reorders, toggles, and removes', () => {
		const { store } = makeHarness();
		const id1 = store.add('alpha', { url: 'http://one:8000' });
		const id2 = store.add('alpha', { url: 'http://two:8000' });
		expect(store.names()).toEqual(['alpha', 'alpha (two:8000)']);

		store.saveCaps(id1, { ready: true });
		expect(store.byId(id1)?.caps).toEqual({ ready: true });
		expect(store.byId(id1)?.capsAt).toEqual(expect.any(Number));

		// Config change clears cached caps and auto-renames when not user-renamed.
		store.update(id1, { model: 'm1' });
		expect(store.byId(id1)?.caps).toBeNull();
		expect(store.byId(id1)?.name).toBe('m1');

		// Explicit rename locks the name; blank rename restores default.
		store.rename(id1, 'Custom');
		expect(store.byId(id1)?.renamed).toBe(true);
		store.update(id1, { model: 'm2' });
		expect(store.byId(id1)?.name).toBe('Custom');

		store.rename(id1, '   ');
		expect(store.byId(id1)?.renamed).toBe(false);
		expect(store.byId(id1)?.name).toBe('m2');

		// Move swaps order; out-of-bounds is a no-op.
		store.move(id2, -1);
		expect(store.all().map((e: GenerationEntry<Kind, Caps>) => e.id)).toEqual([id2, id1]);
		store.move(id2, -1);
		expect(store.all().map((e: GenerationEntry<Kind, Caps>) => e.id)).toEqual([id2, id1]);

		// Disable keeps order in all() but hides from enabled() / byName().
		store.setEnabled(id2, false);
		expect(store.all()).toHaveLength(2);
		expect(store.enabled().map((e) => e.id)).toEqual([id1]);
		expect(store.byName('M2')?.id).toBe(id1);

		store.remove(id1);
		expect(store.all().map((e) => e.id)).toEqual([id2]);
	});
});
