/**
 * The state and handlers a Settings model list shares (Settings → Image
 * generation, Video generation, Music generation, Sound effects, and their
 * Upscalers): the list as saved, the row whose editor is open, where a row
 * runs, and adding, checking and removing a row. Each section hands in its
 * own entry module through {@link ModelListOps}.
 */
import { hostOf } from '#lib/utils/http.ts';
import { inferenceToolchest, type FoundToolchest } from '#lib/toolchest/detect.ts';
import { invalidateTypeAvailability } from '#lib/agent/jobs/types/availability.svelte.ts';
import type { ProbeLike } from '#lib/generation/checkAll.ts';

/** What every list's entries have. */
export interface ListEntry {
	id: string;
	url: string;
}

export interface ModelListOps<E extends ListEntry> {
	/** The list as saved. */
	all: () => E[];
	/** The backend's name, for a row. */
	label: (e: E) => string;
	/** Whether the entry runs on the server at its URL (the default); false names the backend alone. */
	onServer?: (e: E) => boolean;
	/** Add an entry, on the inference server when that is a toolchest; the new entry's id. */
	add: (toolchest: FoundToolchest | null) => string;
	/** Probe one entry and keep what it learns; the list is read again when it answers. */
	probe: (e: E) => Promise<ProbeLike>;
	remove: (e: E) => void;
	/** Whether a change to the list can change which job types are available. */
	jobTypes?: boolean;
}

export class ModelList<E extends ListEntry> {
	/** The list as saved, read again after every change made here or in the editor. */
	entries = $state<E[]>([]);
	/** The row whose editor is open. */
	openId = $state<string | null>(null);
	readonly #ops: ModelListOps<E>;

	constructor(ops: ModelListOps<E>) {
		this.#ops = ops;
		this.entries = ops.all();
	}

	refresh = (): void => {
		this.entries = this.#ops.all();
	};

	/** Tell the job types a change here may have made one available or not. */
	changed = (): void => {
		if (this.#ops.jobTypes) invalidateTypeAvailability();
	};

	/** Where an entry runs, for its row. */
	place = (e: E): string => {
		const label = this.#ops.label(e);
		if (this.#ops.onServer && !this.#ops.onServer(e)) return label;
		return `${label} on ${e.url.trim() ? hostOf(e.url) : 'no address'}`;
	};

	add = (): void => {
		this.openId = this.#ops.add(inferenceToolchest());
		this.refresh();
		this.changed();
	};

	/** One row for Check all: probe it, and keep what it can do when it answers. */
	check = async (e: E): Promise<ProbeLike> => {
		const result = await this.#ops.probe(e);
		if (result.ok) this.refresh();
		return result;
	};

	remove = (e: E): void => {
		this.#ops.remove(e);
		this.refresh();
		if (this.openId === e.id) this.openId = null;
		this.changed();
	};
}

/** A backend's probe and capabilities, as the image, video and music backends give them. */
interface Probed<C> {
	probe(): Promise<ProbeLike>;
	capabilities(): Promise<C>;
}

/**
 * Probe `backend` and save what it can do when it answers; a refusal naming
 * `label` when this build has no such backend.
 */
export async function probeAndSave<C>(
	backend: Probed<C> | null | undefined,
	label: string,
	save: (caps: C) => void
): Promise<ProbeLike> {
	if (!backend) return { ok: false, detail: `${label} isn't in this build.` };
	const result = await backend.probe();
	if (result.ok) save(await backend.capabilities());
	return result;
}
