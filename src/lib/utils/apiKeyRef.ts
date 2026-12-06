/**
 * How a browser (Remote control) names a stored API key in a call the
 * computer Haruspex runs on makes for it: a browser never holds key values.
 * That computer swaps the reference for the key only when Settings holds the
 * key for the very server the call goes to (`owner/host_rpc.rs`). A call the
 * page makes itself, with `fetch`, never sends one.
 */
const KEY_REF = 'haruspex-key-ref:';

export function apiKeyRef(id: string): string {
	return `${KEY_REF}${id}`;
}

export function isApiKeyRef(key: string | null | undefined): boolean {
	return !!key && key.startsWith(KEY_REF);
}

/** `key` for a header the page sends itself: none for a reference. */
export function ownKey(key: string | null | undefined): string {
	return key && !isApiKeyRef(key) ? key.trim() : '';
}
