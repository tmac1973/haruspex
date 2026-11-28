/**
 * The tag chips above the notebook list: which ones show before "+N more".
 */

/** A tag and how many notebooks have it. */
export interface TagCount {
	tag: string;
	count: number;
}

/** Each tag once, with how many of the lists hold it: most used first, then A–Z. */
export function countTags(lists: string[][]): TagCount[] {
	const counts = new Map<string, number>();
	for (const tags of lists) for (const t of new Set(tags)) counts.set(t, (counts.get(t) ?? 0) + 1);
	return [...counts]
		.map(([tag, count]) => ({ tag, count }))
		.sort((a, b) => b.count - a.count || a.tag.localeCompare(b.tag));
}

/** Chips shown before "+N more". */
export const TAG_CHIP_CAP = 8;

/**
 * The chips to show, in the order given (most used first), and how many are
 * left for "+N more". The active tag always shows. With only a couple over
 * the cap, all of them show: "+2 more" saves no room.
 */
export function visibleTags(
	tags: TagCount[],
	active: string | null,
	cap = TAG_CHIP_CAP
): { shown: TagCount[]; hidden: number } {
	if (tags.length <= cap + 2) return { shown: tags, hidden: 0 };
	const shown = tags.slice(0, cap);
	const extra = active !== null && !shown.some((t) => t.tag === active);
	if (extra) {
		const hit = tags.find((t) => t.tag === active);
		if (hit) shown.push(hit);
	}
	return { shown, hidden: tags.length - shown.length };
}

/** Tags whose name holds `query`, ignoring case. */
export function matchTags(tags: TagCount[], query: string): TagCount[] {
	const q = query.trim().toLowerCase();
	return q ? tags.filter((t) => t.tag.toLowerCase().includes(q)) : tags;
}
