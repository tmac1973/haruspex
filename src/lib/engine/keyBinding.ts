/**
 * Which stored API key a Remote control client may send to which server.
 *
 * A key in Settings → API keys is a value with an id, tied to no host: the app
 * sends it wherever an entry naming its id points. So a client that could
 * pair a key id with a URL of its choosing (a probe, a session's or a job's
 * model, a model entry in a settings patch) could have the app send the key
 * there. A client may only use a pairing this computer already has: one
 * made in Settings on the computer, or the one the thing it changes already
 * holds.
 */
import { getSettings, normalizeServerUrl } from '#lib/stores/settings.ts';
import { urlForReport } from '#lib/utils/http.ts';

/** The fields that name a stored key, and those that name where it goes. */
const KEY_FIELDS = ['keyId', 'apiKeyId', 'model_remote_api_key_id'] as const;
const URL_FIELDS = ['url', 'baseUrl', 'remoteBaseUrl', 'model_remote_base_url'] as const;

const pair = (keyId: string, url: string) => `${keyId}\n${normalizeServerUrl(url)}`;

function keyIdOf(o: Record<string, unknown>): string | null {
	for (const f of KEY_FIELDS) {
		const v = o[f];
		if (typeof v === 'string' && v.trim()) return v.trim();
	}
	return null;
}

function urlOf(o: Record<string, unknown>): string {
	for (const f of URL_FIELDS) {
		const v = o[f];
		if (typeof v === 'string' && v.trim()) return v;
	}
	return '';
}

/**
 * Every key-and-server pairing in `value`: each object, at any depth, that
 * names a key id, with the URL beside it ('' when there is none).
 */
export function keyBindings(value: unknown, out = new Set<string>()): Set<string> {
	if (Array.isArray(value)) {
		for (const v of value) keyBindings(v, out);
	} else if (typeof value === 'object' && value !== null) {
		const o = value as Record<string, unknown>;
		const keyId = keyIdOf(o);
		if (keyId) out.add(pair(keyId, urlOf(o)));
		for (const v of Object.values(o)) keyBindings(v, out);
	}
	return out;
}

/** The pairings Settings holds now. */
export function savedKeyBindings(): Set<string> {
	return keyBindings(getSettings());
}

function refusal(keyId: string, url: string): Error {
	const where = url ? urlForReport(normalizeServerUrl(url)) : 'a server with no address';
	return new Error(
		`API key ${keyId} isn't saved for ${where}: pair them in Settings on the computer, or send no key`
	);
}

/**
 * Throws unless `keyId` may go to `url`: no key, or a pairing Settings
 * holds, or one in `also` (what the changed thing already had).
 */
export function assertKeyBound(
	keyId: string | null | undefined,
	url: string,
	also: Iterable<string> = []
): void {
	const id = keyId?.trim();
	if (!id) return;
	const p = pair(id, url);
	if (savedKeyBindings().has(p) || new Set(also).has(p)) return;
	throw refusal(id, url);
}

/**
 * Throws if `after` pairs a key with a server that neither `before` nor
 * Settings does: what a write would add.
 */
export function assertNoNewKeyBindings(before: unknown, after: unknown): void {
	const known = keyBindings(before, savedKeyBindings());
	for (const p of keyBindings(after)) {
		if (known.has(p)) continue;
		const [keyId, url] = p.split('\n');
		throw refusal(keyId, url);
	}
}
