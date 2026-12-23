/**
 * Reading the list of open prompts while events say which come and go.
 *
 * The list is made on the other side before its answer arrives here, so an
 * event that arrives in between is newer than the list. What events said
 * during a read therefore wins over what the list says.
 */
import type { Prompt } from '#lib/engine/types.ts';

export class PromptListReads {
	// Bookkeeping, never rendered: not SvelteSets.
	private reads = new Set<Set<string>>();

	/** An event said that this prompt came or went. */
	noteEvent(promptId: string): void {
		for (const touched of this.reads) touched.add(promptId);
	}

	/**
	 * Run `list`, then give the prompts open now: the list's, except for those
	 * an event told of meanwhile, which are as `current` has them. Undefined
	 * when `list` gave none.
	 */
	async read(
		list: () => Promise<Prompt[] | undefined>,
		current: () => Record<string, Prompt>
	): Promise<Record<string, Prompt> | undefined> {
		const touched = new Set<string>();
		this.reads.add(touched);
		try {
			const listed = await list();
			if (!listed) return undefined;
			return Object.fromEntries([
				...listed.filter((p) => !touched.has(p.promptId)).map((p) => [p.promptId, p]),
				...Object.entries(current()).filter(([id]) => touched.has(id))
			]) as Record<string, Prompt>;
		} finally {
			this.reads.delete(touched);
		}
	}
}
