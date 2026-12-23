/**
 * What is typed into a card's editor until it is saved. It saves with the
 * version the typing was based on, so a change made elsewhere meanwhile is
 * seen rather than written over; then both texts are kept until the user
 * picks one. One save runs at a time, so an edit never clashes with itself.
 */
import { tick } from 'svelte';
import type { NotebookCard } from '#lib/notebooks/api.ts';
import { saveCard } from '#lib/stores/notebooks.svelte.ts';

const SAVE_AFTER_MS = 1000;

/** Typing that wasn't saved when its card left the screen, for when it is back. */
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const unsaved = new Map<string, { base: NotebookCard; text: string }>();

/** Whether `cardId` was left with typing that couldn't be saved. */
export function hasUnsaved(cardId: string): boolean {
	return unsaved.has(cardId);
}

export class BodyDraft {
	/** The card changed elsewhere under unsaved typing: nothing saves until one is picked. */
	conflict = $state(false);
	/** The text in the editor. */
	text: string;
	/** The card as the text was based on it. */
	#base: NotebookCard;
	#timer: ReturnType<typeof setTimeout> | null = null;
	#queue: Promise<unknown> = Promise.resolve();
	#saving = false;
	#now: () => NotebookCard;
	#show: (body: string) => void;

	/** `now` is the card as stored; `show` puts another text in the editor. */
	constructor(now: () => NotebookCard, show: (body: string) => void) {
		const card = now();
		const left = unsaved.get(card.id);
		unsaved.delete(card.id);
		this.#base = left?.base ?? card;
		this.text = left?.text ?? card.body;
		this.#now = now;
		this.#show = show;
	}

	get dirty(): boolean {
		return this.text !== this.#base.body;
	}

	/** The user typed: save a second after they stop. */
	type(text: string): void {
		this.text = text;
		this.#later();
	}

	#later(): void {
		if (this.#timer) clearTimeout(this.#timer);
		this.#timer = setTimeout(() => void this.flush(), SAVE_AFTER_MS);
	}

	/** Save now. The card as saved, or null when the typing is still unsaved. */
	flush(): Promise<NotebookCard | null> {
		if (this.#timer) clearTimeout(this.#timer);
		this.#timer = null;
		return this.#next(() => this.#save());
	}

	/** Save the card's meta, whatever is typed or changed meanwhile. */
	saveMeta(make: (card: NotebookCard) => string): Promise<void> {
		return this.#next(async () => {
			await this.#save();
			const now = this.#now();
			const at = now.version > this.#base.version ? now : this.#base;
			const saved = await saveCard(at, { meta: make(at) });
			if (saved?.body === this.#base.body) this.#base = saved;
		});
	}

	/** The stored card may have changed: take it up, or say it clashes with the typing. */
	follow(): void {
		if (!this.#saving) this.#follow();
	}

	/** Save the typing over the other change, which History keeps. */
	keepMine(): Promise<NotebookCard | null> {
		this.#base = this.#now();
		this.conflict = false;
		return this.flush();
	}

	/** Drop the typing for the card as stored. */
	takeOther(): void {
		this.#base = this.#now();
		this.text = this.#base.body;
		this.conflict = false;
		this.#show(this.text);
	}

	/** The editor is closing: save, and keep the typing for next time if that fails. */
	async stop(): Promise<void> {
		// The component's props are gone once it is.
		const last = this.#now() ?? this.#base;
		this.#now = () => last;
		this.#show = () => {};
		if (this.dirty && !(await this.flush())) {
			unsaved.set(this.#base.id, { base: this.#base, text: this.text });
		}
	}

	#next<T>(work: () => Promise<T>): Promise<T> {
		const run = this.#queue.then(work);
		this.#queue = run.catch(() => {});
		return run;
	}

	async #save(): Promise<NotebookCard | null> {
		this.#saving = true;
		try {
			while (this.dirty && !this.conflict) {
				const body = this.text;
				const base = this.#base;
				const saved = await saveCard(base, { body });
				if (saved) {
					this.#base = { ...saved, body };
					continue;
				}
				// A conflict re-read the card. Only its title or output may have
				// changed: then the typing still fits, and saves on the new version.
				await tick();
				this.#follow();
				if (this.#base === base) return null;
			}
		} finally {
			this.#saving = false;
		}
		this.#follow();
		return this.conflict ? null : this.#base;
	}

	#follow(): void {
		const now = this.#now();
		if (now.version <= this.#base.version) return;
		if (now.body === this.#base.body || now.body === this.text) {
			this.#base = now;
			if (this.conflict) this.#later();
			this.conflict = false;
		} else if (this.dirty) {
			this.conflict = true;
		} else {
			this.#base = now;
			this.text = now.body;
			this.#show(now.body);
		}
	}
}
