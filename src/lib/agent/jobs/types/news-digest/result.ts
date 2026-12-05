/** What a News run stores, as Home's card reads it. */

/** What the card shows for one picked item. */
export interface NewsItem {
	id: string;
	summary: string;
	source: {
		title: string;
		link: string;
		source: string;
		published: number | null;
		/** The feed's own summary. */
		excerpt: string;
	};
}
