/**
 * Small fetch and URL helpers shared by the clients (`#lib/api`,
 * `#lib/openrouter`, the generation backends) and the rows that name a server.
 */

/** Best-effort error body of a non-2xx response ('Unknown error' if unreadable). */
export function readErrorText(res: Response): Promise<string> {
	return res.text().catch(() => 'Unknown error');
}

/** The `error` member of a refusal's JSON body; undefined when there is none or it isn't JSON. */
function errorField(body: string): unknown {
	try {
		const v: unknown = JSON.parse(body);
		return v && typeof v === 'object' ? (v as { error?: unknown }).error : undefined;
	} catch {
		return undefined;
	}
}

/** A non-empty string, or null. */
const nonEmpty = (x: unknown): string | null => (typeof x === 'string' && x ? x : null);

/**
 * The OpenAI-style `{"error":{"message","code"}}` of a refusal (Lemonade,
 * llama-toolchest), each field null when missing or empty.
 */
export function errorBody(body: string): { message: string | null; code: string | null } {
	const e = errorField(body) as { message?: unknown; code?: unknown } | null | undefined;
	return { message: nonEmpty(e?.message), code: nonEmpty(e?.code) };
}

/** The bare `{"error": "..."}` of a refusal (ace-server), or null. */
export function errorText(body: string): string | null {
	return nonEmpty(errorField(body));
}

/** A configured base URL without surrounding whitespace or trailing slashes. */
export function trimUrl(base: string): string {
	return base.trim().replace(/\/+$/, '');
}

/** A URL's `host` (with its port), or null when it has none or isn't a URL. */
export function urlHost(url: string): string | null {
	try {
		return new URL(url).host || null;
	} catch {
		return null;
	}
}

/** The host a base URL names, for a sentence; the URL itself when it names none. */
export function hostOf(baseUrl: string): string {
	return urlHost(baseUrl) ?? baseUrl;
}

/** A page's site as a reader names it (`example.com` for `https://www.example.com/a`), or null. */
export function siteName(url: string): string | null {
	try {
		return new URL(url).hostname.replace(/^www\./, '') || null;
	} catch {
		return null;
	}
}

/**
 * A configured URL as it may appear in a log or a public issue: scheme, host,
 * port and path. Userinfo (`user:pass@`), the query string (`?key=…`) and the
 * fragment go, since any of them can hold a credential.
 */
export function urlForReport(url: string): string {
	if (!url) return '';
	try {
		const u = new URL(url);
		return `${u.protocol}//${u.host}${u.pathname === '/' ? '' : u.pathname}`;
	} catch {
		return '(not a valid URL)';
	}
}
