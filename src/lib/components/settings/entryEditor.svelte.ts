/**
 * Shared reactive controller for generation-entry editors
 * (`ImageEntryEditor`, `VideoEntryEditor`, `UpscalerEntryEditor`).
 *
 * Manages local input copies (`name`, `url`, `keyId`, `model`), commit
 * handlers (`patch`, `saveName`, `saveUrl`, `pickServer`, `chooseKey`,
 * `chooseModel`), probe lifecycle with monotonic sequence guard, and
 * automatic probe-on-open.
 */

import type { GenerationEntry } from '#lib/generation/entry.ts';
import { pickedServer } from '#lib/stores/generationServers.svelte.ts';
import type { GenerationServer } from '#lib/stores/settings.ts';
import { errMessage } from '#lib/utils/error.ts';

export interface EntryProbeBase {
	ok: boolean;
	detail: string;
}

export interface EntryEditorConfig<
	E extends GenerationEntry<string, unknown>,
	P extends EntryProbeBase
> {
	initial: E;
	current: () => E;
	update: (patch: Partial<Omit<E, 'id'>>) => void;
	rename: (name: string) => void;
	onChange: () => void;
	/** Whether the current backend/url can be probed automatically. */
	canProbe: (fields: { url: string }) => boolean;
	/** Run the backend probe; return null if a follow-up probe took over. */
	runProbe: (saved: E) => Promise<P | null>;
	/** Build a failed probe result when `runProbe` throws. */
	errorResult: (detail: string) => P;
}

export class EntryEditor<E extends GenerationEntry<string, unknown>, P extends EntryProbeBase> {
	name = $state('');
	url = $state('');
	keyId = $state<string | null>(null);
	model = $state('');
	probing = $state(false);
	probeResult = $state<P | null>(null);
	probeCount = $state(0);

	private probedOnOpen = false;
	private probeSeq = 0;
	private readonly config: EntryEditorConfig<E, P>;

	constructor(config: EntryEditorConfig<E, P>) {
		this.config = config;
		this.name = config.initial.name;
		this.url = config.initial.url;
		this.keyId = config.initial.keyId;
		this.model = config.initial.model;

		$effect(() => {
			if (!this.probedOnOpen && this.config.canProbe({ url: this.url })) {
				this.probedOnOpen = true;
				void this.probe();
			}
		});
	}

	current = (): E => this.config.current();

	patch = (p: Partial<Omit<E, 'id'>>): void => {
		this.config.update(p);
		this.name = this.current().name;
		this.config.onChange();
	};

	probe = async (): Promise<void> => {
		const seq = ++this.probeSeq;
		this.probing = true;
		this.probeResult = null;
		try {
			const res = await this.config.runProbe(this.current());
			if (seq === this.probeSeq && res !== null) this.probeResult = res;
		} catch (e) {
			if (seq === this.probeSeq) this.probeResult = this.config.errorResult(errMessage(e));
		} finally {
			if (seq === this.probeSeq) this.probing = false;
		}
	};

	resetProbe = (): void => {
		this.probeSeq++;
		this.probing = false;
		this.probeResult = null;
		this.probeCount = 0;
		this.probedOnOpen = false;
	};

	pickServer = (saved: GenerationServer | null): void => {
		({ url: this.url, keyId: this.keyId } = pickedServer(saved, this.keyId));
		this.patch({ url: this.url, keyId: this.keyId } as Partial<Omit<E, 'id'>>);
		this.probeResult = null;
		if (this.url) void this.probe();
	};

	saveUrl = (): void => {
		const next = this.url.trim();
		if (next === this.current().url) return;
		this.patch({ url: next } as Partial<Omit<E, 'id'>>);
		if (next) void this.probe();
	};

	chooseKey = (next: string | null): void => {
		this.keyId = next;
		this.patch({ keyId: next } as Partial<Omit<E, 'id'>>);
		if (this.config.canProbe({ url: this.url })) void this.probe();
	};

	chooseModel = (e: Event): void => {
		this.model = (e.currentTarget as HTMLSelectElement).value;
		this.patch({ model: this.model } as Partial<Omit<E, 'id'>>);
		void this.probe();
	};

	saveName = (): void => {
		this.config.rename(this.name);
		this.name = this.current().name;
		this.config.onChange();
	};
}
