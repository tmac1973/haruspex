import { errMessage } from '#lib/utils/error.ts';

/**
 * Select mode for a list: a checkbox per row, shift-click for a range, then
 * one action (delete) for every row picked. Chat's conversation list and
 * Code's session list share it, with `SelectFooter.svelte` under the list.
 *
 * A row's key says where it lives: `local:<id>` for this computer's, or
 * `<instance id>:<id>` for another computer's (`rowKey`, `splitRowKey`).
 */
export class RowSelection {
	selecting = $state(false);
	#selected = $state<Record<string, true>>({});
	#lastToggled: string | null = null;
	readonly #shown: () => string[];

	/** `shown`: every row on screen that can be selected, in order. */
	constructor(shown: () => string[]) {
		this.#shown = shown;
	}

	/** The selected rows still on screen, in order. */
	get keys(): string[] {
		return this.#shown().filter((k) => this.#selected[k]);
	}

	has(key: string): boolean {
		return !!this.#selected[key];
	}

	/** Toggle `key`; with `range`, set every row from the last one toggled to it alike. */
	toggle(key: string, range: boolean): void {
		const shown = this.#shown();
		const on = !this.#selected[key];
		const from = this.#lastToggled ? shown.indexOf(this.#lastToggled) : -1;
		const to = shown.indexOf(key);
		const keys =
			range && from >= 0 && to >= 0
				? shown.slice(Math.min(from, to), Math.max(from, to) + 1)
				: [key];
		const next = { ...this.#selected };
		for (const k of keys) {
			if (on) next[k] = true;
			else delete next[k];
		}
		this.#selected = next;
		this.#lastToggled = key;
	}

	start(): void {
		this.selecting = true;
	}

	stop(): void {
		this.selecting = false;
		this.#selected = {};
		this.#lastToggled = null;
	}

	selectAllShown(): void {
		this.#selected = Object.fromEntries(this.#shown().map((k) => [k, true as const]));
	}

	/**
	 * How many selected rows each computer has, this one first, for the
	 * confirm dialog: "2 on this computer, 1 on nas".
	 */
	countsByComputer(peers: { id: string; name: string }[]): string {
		const keys = this.keys;
		const counts: string[] = [];
		const local = keys.filter((k) => k.startsWith('local:')).length;
		if (local) counts.push(`${local} on this computer`);
		for (const peer of peers) {
			const n = keys.filter((k) => k.startsWith(`${peer.id}:`)).length;
			if (n) counts.push(`${n} on ${peer.name}`);
		}
		return counts.join(', ');
	}

	/**
	 * Leave select mode and run `remove` on each selected row in turn.
	 * Returns why the ones that failed did, so the list can say so once.
	 */
	async removeSelected(remove: (where: string, id: string) => Promise<unknown>): Promise<string[]> {
		const keys = this.keys;
		this.stop();
		const failures: string[] = [];
		for (const key of keys) {
			const { where, id } = splitRowKey(key);
			try {
				await remove(where, id);
			} catch (e) {
				failures.push(errMessage(e));
			}
		}
		return failures;
	}
}

/** A row's key: `where` is `local` or another computer's instance id. */
export function rowKey(where: string, id: string): string {
	return `${where}:${id}`;
}

export function splitRowKey(key: string): { where: string; id: string } {
	const at = key.indexOf(':');
	return { where: key.slice(0, at), id: key.slice(at + 1) };
}
