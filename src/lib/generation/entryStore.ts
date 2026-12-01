/**
 * Generic CRUD store for a `GenerationEntry<B, C>[]` list in Settings.
 *
 * Shared by image models (`#lib/image/entries.ts`), video models
 * (`#lib/videogen/entries.ts`), and picture/video upscalers
 * (`#lib/upscale/entries.ts`).
 */

import {
	enabledEntries,
	uniqueName,
	withEnabled,
	type GenerationEntry
} from '#lib/generation/entry.ts';
import { hostOf } from '#lib/toolchest/client.ts';

export interface GenerationEntryStoreConfig<B extends string, C> {
	read: () => GenerationEntry<B, C>[] | unknown;
	write: (list: GenerationEntry<B, C>[]) => void;
	defaultName: (e: Pick<GenerationEntry<B, C>, 'backend' | 'model'>) => string;
}

export interface GenerationEntryStore<B extends string, C> {
	all(): GenerationEntry<B, C>[];
	enabled(): GenerationEntry<B, C>[];
	first(): GenerationEntry<B, C> | null;
	names(): string[];
	byId(id: string): GenerationEntry<B, C> | undefined;
	byName(name: string): GenerationEntry<B, C> | undefined;
	blank(backend: B, fill?: Partial<Omit<GenerationEntry<B, C>, 'backend'>>): GenerationEntry<B, C>;
	add(
		backend: B,
		fill?: Partial<Pick<GenerationEntry<B, C>, 'url' | 'keyId' | 'model' | 'caps'>>
	): string;
	update(id: string, patch: Partial<Omit<GenerationEntry<B, C>, 'id'>>): void;
	rename(id: string, name: string): void;
	move(id: string, delta: -1 | 1): void;
	remove(id: string): void;
	setEnabled(id: string, on: boolean): void;
	saveCaps(id: string, caps: C): void;
}

function configChanged<B extends string, C>(
	prev: GenerationEntry<B, C>,
	next: GenerationEntry<B, C>
): boolean {
	return (
		next.backend !== prev.backend ||
		next.url !== prev.url ||
		next.keyId !== prev.keyId ||
		next.model !== prev.model ||
		JSON.stringify(next.options) !== JSON.stringify(prev.options)
	);
}

function makeFreeName<B extends string, C>(
	list: readonly GenerationEntry<B, C>[],
	name: string,
	e: Pick<GenerationEntry<B, C>, 'id' | 'url'>
): string {
	const taken = list.filter((o) => o.id !== e.id).map((o) => o.name);
	return uniqueName(name, e.url.trim() ? hostOf(e.url) : '', taken);
}

function makeBlank<B extends string, C>(
	defaultName: GenerationEntryStoreConfig<B, C>['defaultName'],
	backend: B,
	fill: Partial<Omit<GenerationEntry<B, C>, 'backend'>> = {}
): GenerationEntry<B, C> {
	const model = fill.model ?? '';
	return {
		id: fill.id ?? backend,
		name: fill.name ?? defaultName({ backend, model }),
		backend,
		url: fill.url ?? '',
		keyId: fill.keyId ?? null,
		model,
		options: fill.options ?? {},
		caps: fill.caps ?? null,
		capsAt: fill.capsAt ?? null,
		renamed: fill.renamed ?? false
	};
}

function applyEntryPatch<B extends string, C>(
	list: readonly GenerationEntry<B, C>[],
	defaultName: GenerationEntryStoreConfig<B, C>['defaultName'],
	id: string,
	patch: Partial<Omit<GenerationEntry<B, C>, 'id'>>
): GenerationEntry<B, C>[] {
	return list.map((e) => {
		if (e.id !== id) return e;
		const next = { ...e, ...patch };
		if (configChanged(e, next) && !('caps' in patch)) {
			next.caps = null;
			next.capsAt = null;
		}
		if (!next.renamed && (next.model !== e.model || next.backend !== e.backend)) {
			next.name = makeFreeName(list, defaultName(next), next);
		}
		return next;
	});
}

function moveInList<E extends { id: string }>(
	list: readonly E[],
	id: string,
	delta: -1 | 1
): E[] | null {
	const next = [...list];
	const at = next.findIndex((e) => e.id === id);
	const to = at + delta;
	if (at < 0 || to < 0 || to >= next.length) return null;
	[next[at], next[to]] = [next[to], next[at]];
	return next;
}

export function createGenerationEntryStore<B extends string, C>(
	config: GenerationEntryStoreConfig<B, C>
): GenerationEntryStore<B, C> {
	type Entry = GenerationEntry<B, C>;

	const all = (): Entry[] => {
		const raw = config.read();
		return Array.isArray(raw) ? (raw as Entry[]) : [];
	};
	const enabled = (): Entry[] => enabledEntries(all());
	const byId = (id: string): Entry | undefined => all().find((e) => e.id === id);
	const blank = (backend: B, fill: Partial<Omit<Entry, 'backend'>> = {}): Entry =>
		makeBlank(config.defaultName, backend, fill);
	const update = (id: string, patch: Partial<Omit<Entry, 'id'>>): void =>
		config.write(applyEntryPatch(all(), config.defaultName, id, patch));

	return {
		all,
		enabled,
		first: () => enabled()[0] ?? null,
		names: () => enabled().map((e) => e.name),
		byId,
		byName: (name) => {
			const want = name.trim().toLowerCase();
			return enabled().find((e) => e.name.toLowerCase() === want);
		},
		blank,
		add(backend, fill = {}) {
			const list = all();
			const id = crypto.randomUUID();
			const url = fill.url ?? '';
			const model = fill.model ?? '';
			const entry = blank(backend, {
				id,
				name: makeFreeName(list, config.defaultName({ backend, model }), { id, url }),
				url,
				keyId: fill.keyId ?? null,
				model,
				caps: fill.caps ? structuredClone(fill.caps) : null,
				capsAt: fill.caps ? Date.now() : null
			});
			config.write([...list, entry]);
			return id;
		},
		update,
		rename(id, name) {
			const e = byId(id);
			if (!e) return;
			const own = name.trim();
			update(id, {
				name: makeFreeName(all(), own || config.defaultName(e), e),
				renamed: own !== ''
			});
		},
		move(id, delta) {
			const next = moveInList(all(), id, delta);
			if (next) config.write(next);
		},
		remove: (id) => config.write(all().filter((e) => e.id !== id)),
		setEnabled: (id, on) => config.write(all().map((e) => (e.id === id ? withEnabled(e, on) : e))),
		saveCaps(id, caps) {
			const list = all();
			const at = list.findIndex((e) => e.id === id);
			if (at < 0 || JSON.stringify(list[at].caps) === JSON.stringify(caps)) return;
			config.write(
				list.map((e, i) =>
					i === at ? { ...e, caps: structuredClone(caps), capsAt: Date.now() } : e
				)
			);
		}
	};
}
