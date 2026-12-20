/**
 * An email's HTML made ready for the reader's sandboxed frame.
 *
 * The frame runs no script (its sandbox has no `allow-scripts`), so this is
 * not what keeps the app safe. It keeps the message private and quiet: no
 * request leaves for a picture, a style sheet or a font on the web (they
 * tell the sender the mail was opened), and nothing refreshes the frame to
 * another page. Pictures sent inside the message come as `data:` addresses
 * from Rust and still show, and so do web pictures once the user asks for
 * them and Rust has fetched them.
 */

/** Elements that load, embed or run something; none of them is content. */
const DROPPED =
	'script, noscript, iframe, frame, frameset, object, embed, applet, base, link, meta';

/** The frame's own policy: inline styles and `data:` pictures and fonts only. */
const POLICY = "default-src 'none'; img-src data:; style-src 'unsafe-inline'; font-src data:";

/** Mail is written for a white page; a narrow reader still fits it. */
const BASE_STYLE = `html { background: #fff; color: #1a1a1a; }
body { margin: 8px; font-family: system-ui, sans-serif; font-size: 14px; overflow-wrap: anywhere; }
img { max-width: 100%; height: auto; }
table { max-width: 100%; }`;

function isRemote(url: string | null): boolean {
	return !!url && !url.trim().toLowerCase().startsWith('data:');
}

/** A picture's web address as written in the message, or null if it isn't one. */
function webAddress(raw: string | null): string | null {
	const url = raw?.trim() ?? '';
	const full = url.startsWith('//') ? `https:${url}` : url;
	return /^https?:\/\//i.test(full) ? full : null;
}

/** Elements whose `src` is a picture. */
const PICTURES = 'img, source';

/**
 * The web pictures in a message, for "Show pictures": each address once, in
 * the order they appear.
 */
export function remotePictures(html: string): string[] {
	const doc = new DOMParser().parseFromString(html, 'text/html');
	const urls = new Set<string>();
	for (const el of doc.querySelectorAll(PICTURES)) {
		const url = webAddress(el.getAttribute('src'));
		if (url) urls.add(url);
	}
	for (const el of doc.querySelectorAll('[background]')) {
		const url = webAddress(el.getAttribute('background'));
		if (url) urls.add(url);
	}
	return [...urls];
}

/**
 * The document to put in the frame's `srcdoc`. `pictures` maps a web picture's
 * address to the `data:` address Rust fetched it as ("Show pictures"); a web
 * picture without one is blanked.
 */
export function prepareEmailHtml(html: string, pictures: Record<string, string> = {}): string {
	const doc = new DOMParser().parseFromString(html, 'text/html');
	for (const el of doc.querySelectorAll(DROPPED)) el.remove();
	const fetched = (raw: string | null) => {
		const url = webAddress(raw);
		return url ? pictures[url] : undefined;
	};

	for (const el of doc.querySelectorAll('*')) {
		for (const attr of [...el.attributes]) {
			if (attr.name.toLowerCase().startsWith('on')) el.removeAttribute(attr.name);
		}
		// Old-style backgrounds on tables and cells load like pictures.
		const background = el.getAttribute('background');
		if (isRemote(background)) {
			const data = fetched(background);
			if (data) el.setAttribute('background', data);
			else el.removeAttribute('background');
		}
	}
	for (const img of doc.querySelectorAll(PICTURES)) {
		img.removeAttribute('srcset');
		const src = img.getAttribute('src');
		if (!isRemote(src)) continue;
		const data = fetched(src);
		if (data) img.setAttribute('src', data);
		else img.removeAttribute('src');
	}

	const policy = doc.createElement('meta');
	policy.setAttribute('http-equiv', 'Content-Security-Policy');
	policy.setAttribute('content', POLICY);
	const style = doc.createElement('style');
	style.textContent = BASE_STYLE;
	// The policy first, so it covers everything after it; the base style
	// before the sender's, so theirs wins.
	doc.head.prepend(policy, style);
	return `<!DOCTYPE html>${doc.documentElement.outerHTML}`;
}

/** The web address a click in the message should open, or null. */
export function linkTarget(target: EventTarget | null): string | null {
	const el = target as Element | null;
	const a = el?.closest?.('a[href]');
	const href = a?.getAttribute('href')?.trim();
	if (!href) return null;
	return /^https?:\/\//i.test(href) ? href : null;
}
