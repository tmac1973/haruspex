/** Feeds the news digest's editor offers. Core's job fetches and reads them. */

/** A few general and tech feeds to start from, each checked to serve XML. */
export const PRESET_FEEDS: { name: string; url: string }[] = [
	{ name: 'BBC News — World', url: 'https://feeds.bbci.co.uk/news/world/rss.xml' },
	{ name: 'The Guardian — World', url: 'https://www.theguardian.com/world/rss' },
	{ name: 'NPR News', url: 'https://feeds.npr.org/1001/rss.xml' },
	{ name: 'Ars Technica', url: 'https://feeds.arstechnica.com/arstechnica/index' },
	{ name: 'Hacker News — front page', url: 'https://hnrss.org/frontpage' }
];
