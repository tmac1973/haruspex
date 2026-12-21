/**
 * Settings, for clients other than the Settings panel: read them, and change
 * the ones a test or a remote setup needs, without stopping the app to edit
 * its store. Main window only, and only for a device with the `settings`
 * scope (`src-tauri/crates/haruspex-services/src/owner/clients.rs`).
 *
 * Secrets never cross: a read blanks them and says where, and a patch that
 * names one is refused. So are the settings that decide who reaches this
 * computer or what it runs on its own (Remote control, guest chat, the MCP
 * servers and accounts): those are changed in Settings, on the computer.
 *
 * A value is read where it is used, so most changes apply at the next turn.
 * One that Settings applies by starting or stopping something (the model
 * server, the bundled image engine) isn't applied by this.
 */
import { getSettings, updateSettings, type AppSettings } from '#lib/stores/settings.ts';
import { urlForReport } from '#lib/utils/http.ts';
import { snapshot } from '#lib/utils/snapshot.ts';
import { assertNoNewKeyBindings } from '#lib/engine/keyBinding.ts';

/**
 * Every field that holds a secret, wherever it sits. A new one goes here:
 * `settings.test.ts` reads every field name the settings' types declare and
 * fails on one that looks like a secret but is in neither this list nor
 * `NOT_SECRETS`.
 */
export const SECRET_FIELDS = new Set([
	'braveApiKey',
	'remoteApiKey',
	'remoteAccessToken',
	'password',
	// A backup's passphrase, handed to a restore.
	'passphrase',
	// A Google client's secret, handed to a Back up job's Drive sign-in.
	'clientSecret',
	// A ComfyUI call's key.
	'api_key',
	// A backend descriptor or per-request override's Bearer API key.
	'apiKey',
	// A paired client's token. An ONVIF preset's `token` is only its id, but
	// it shares the name, and blanking it hides nothing anyone needs.
	'token'
]);

/** Names that look like a secret's but aren't one, or are handled apart. */
export const NOT_SECRETS = new Set([
	// The API-key store: each entry's `value` is blanked below.
	'apiKeys',
	// Numbers: LLM token limits, not auth tokens.
	'maxResponseTokens',
	'maxTokens',
	// LLM token counts on stream usage and context-overflow errors, not auth tokens.
	'prompt_tokens',
	'completion_tokens',
	'total_tokens',
	'actual_tokens',
	'limit_tokens',
	// Names an ONVIF media profile.
	'profileToken',
	// An MCP server's secrets map (`SECRET_MAPS`), and the names of the ones
	// kept in the store.
	'secrets',
	'storedSecrets',
	// How a peer or a mail was authenticated, not with what.
	'auth',
	// Whether a remote server's own app has a secret (`OwnApp`), not the secret.
	'hasSecret'
]);

/**
 * What a secret's name looks like. A field that matches and is in neither
 * list is still blanked: a helper's free-form config (`codeHelperConfig`)
 * isn't in the types the test reads, and a wrong guess there hides a value
 * rather than showing a key.
 */
export const SECRET_LOOKING =
	/(api_?key|token|password|passphrase|secret|cookie|credential|bearer|auth|private_?key)s?$/i;

/** Whether the field `key` holds a secret. */
function isSecretKey(key: string): boolean {
	return SECRET_FIELDS.has(key) || (SECRET_LOOKING.test(key) && !NOT_SECRETS.has(key));
}

/** Objects whose every value is a secret: an MCP server's `secrets`. */
const SECRET_MAPS = new Set(['secrets']);

/**
 * Arrays whose every item may be a secret: a custom MCP server's `args`
 * (`--api-key=…`), which stay in the settings blob.
 */
const SECRET_LISTS = new Set(['args']);

/**
 * Top-level maps keyed by helper id. A patch replaces an entry under one
 * whole, whether or not it existed, so the API can set up a helper it hasn't
 * seen yet: `{ codeHelperConfig: { search: {…} } }`.
 */
const OPEN_MAPS = new Set(['codeHelpers', 'codeHelperConfig']);

/** A URL with a part that can carry a credential: `user:pw@`, `?token=…`, `#…`. */
const URL_WITH_CREDENTIAL = /^[a-z][a-z0-9+.-]*:\/\/([^/?#]*@|[^?#]*[?#])/i;

/**
 * Top-level settings a patch may not touch. The API-key store and the
 * integrations hold secrets; peers, proxies and cameras bind stored
 * credentials to endpoints; the rest decide who can reach this computer.
 * Saved generation servers and model entries bind keys too, but by id, which
 * `assertNoNewKeyBindings` holds to the pairings already saved: a patch may
 * add a server without a key.
 */
const REFUSED = [
	{ test: (k: string) => k === 'apiKeys', where: 'Settings → API keys' },
	{ test: (k: string) => k === 'integrations', where: 'Settings → Integrations' },
	{ test: (k: string) => k.startsWith('ownerApi'), where: 'Settings → Remote control' },
	{ test: (k: string) => k.startsWith('remoteAccess'), where: 'Settings → Guest chat' },
	{ test: (k: string) => k === 'peers', where: 'Settings → Computers' },
	{ test: (k: string) => k === 'proxy' || k === 'searchProxy', where: 'Settings → Network' },
	{ test: (k: string) => k === 'cameras', where: 'Settings → Cameras' }
];

/** Nested paths a remote patch may not touch (they bind stored API keys to URLs). */
const REFUSED_PATHS: Record<string, string> = {
	'inferenceBackend.remoteServers': 'Settings → Models'
};

type Json = null | boolean | number | string | Json[] | { [k: string]: Json };

const isObject = (v: unknown): v is Record<string, Json> =>
	typeof v === 'object' && v !== null && !Array.isArray(v);

/** `v` as `settings.get` shows it, given the key it sits under. */
function redactString(v: string, key: string, inApiKeys: boolean): string {
	if (v === '') return v;
	if (isSecretKey(key) || SECRET_LISTS.has(key) || (inApiKeys && key === 'value')) return '';
	// A base URL, a remote MCP server or a proxy can hold its credential in
	// the URL: keep where it points, drop the rest.
	return URL_WITH_CREDENTIAL.test(v) ? urlForReport(v) : v;
}

/**
 * A plain copy with every secret blanked, the paths that were blanked, and
 * the values that were blanked whole (`secrets`; a URL's credential isn't
 * one of them). Only strings that are set count: an empty one hides nothing.
 * A URL that could carry a credential keeps its scheme, host and path.
 */
export function redactSecrets(value: unknown): {
	value: Json;
	redacted: string[];
	secrets: string[];
} {
	const redacted: string[] = [];
	const secrets: string[] = [];
	const walk = (v: Json, path: string, key: string, inApiKeys: boolean): Json => {
		if (typeof v === 'string') {
			const out = redactString(v, key, inApiKeys);
			if (out !== v) redacted.push(path);
			if (out === '' && v !== '') secrets.push(v);
			return out;
		}
		if (Array.isArray(v)) return v.map((x, i) => walk(x, `${path}[${i}]`, key, inApiKeys));
		if (isObject(v)) {
			const out: Record<string, Json> = {};
			for (const [k, x] of Object.entries(v)) {
				const at = path ? `${path}.${k}` : k;
				if (SECRET_MAPS.has(k) && isObject(x)) {
					out[k] = Object.fromEntries(
						Object.entries(x).map(([name, s]) => {
							if (typeof s === 'string' && s !== '') {
								redacted.push(`${at}.${name}`);
								secrets.push(s);
								return [name, ''];
							}
							return [name, s];
						})
					);
					continue;
				}
				out[k] = walk(x, at, k, inApiKeys || (path === '' && k === 'apiKeys'));
			}
			return out;
		}
		return v;
	};
	const plain = snapshot(value) as Json;
	return { value: walk(plain, '', '', false), redacted, secrets };
}

/**
 * Every secret the settings hold inline: on a computer with no keychain or
 * secret file, passwords and keys stay in the settings, where the Rust side
 * that redacts the log by value never sees them.
 */
export function inlineSecrets(): string[] {
	return redactSecrets(getSettings()).secrets;
}

/** The settings, secrets blanked; `keys` picks top-level settings. */
export function readSettings(keys?: string[]): { settings: Json; redacted: string[] } {
	const all = getSettings() as unknown as Record<string, unknown>;
	if (keys?.length) {
		const unknown = keys.filter((k) => !(k in all));
		if (unknown.length) throw new Error(`no such setting: ${unknown.join(', ')}`);
	}
	const picked = keys?.length ? Object.fromEntries(keys.map((k) => [k, all[k]])) : all;
	const { value, redacted } = redactSecrets(picked);
	return { settings: value, redacted };
}

const kind = (v: unknown) => (v === null ? 'null' : Array.isArray(v) ? 'array' : typeof v);

/** Throws on a secret anywhere in `value`, which sits at `path`. */
function refuseSecrets(value: Json, path: string): void {
	if (Array.isArray(value)) value.forEach((x, i) => refuseSecrets(x, `${path}[${i}]`));
	if (!isObject(value)) return;
	for (const [k, v] of Object.entries(value)) {
		const at = `${path}.${k}`;
		if (isSecretKey(k) || SECRET_MAPS.has(k) || SECRET_LISTS.has(k)) {
			throw new Error(`${at} is a secret: set it in Settings on the computer`);
		}
		if (k === 'passwordRef') {
			throw new Error(`${at} can't be changed remotely: use Settings on the computer`);
		}
		refuseSecrets(v, at);
	}
}

/**
 * `patch` laid over `current`: objects merged key by key, anything else
 * replaced. Throws on a key `current` hasn't got, on a secret, and on a value
 * of another type than the one it replaces (null fits any). An entry directly
 * under an `OPEN_MAPS` key is the exception: replaced whole, new or not.
 */
export function mergePatch(current: Json, patch: Json, path: string): Json {
	if (!isObject(patch) || !isObject(current)) {
		if (current !== null && patch !== null && kind(current) !== kind(patch)) {
			throw new Error(`${path} takes ${a(kind(current))}, not ${a(kind(patch))}`);
		}
		if (Array.isArray(patch) || isObject(patch)) {
			refuseSecrets(patch, path);
		}
		return patch;
	}
	const out: Record<string, Json> = { ...current };
	for (const [k, v] of Object.entries(patch)) {
		const at = path ? `${path}.${k}` : k;
		const refusedPath = REFUSED_PATHS[at];
		if (refusedPath) {
			throw new Error(`${at} can't be changed remotely: use ${refusedPath}`);
		}
		if (isSecretKey(k) || SECRET_MAPS.has(k) || SECRET_LISTS.has(k)) {
			throw new Error(`${at} is a secret: set it in Settings on the computer`);
		}
		if (k === 'passwordRef') {
			throw new Error(`${at} can't be changed remotely: use Settings on the computer`);
		}
		if (!(k in current)) throw new Error(`no such setting: ${at}`);
		if (path === '' && OPEN_MAPS.has(k) && isObject(v) && isObject(current[k])) {
			refuseSecrets(v, at);
			out[k] = { ...current[k], ...v };
			continue;
		}
		out[k] = mergePatch(current[k], v, at);
	}
	return out;
}

const a = (k: string) => (/^[aeiou]/.test(k) ? `an ${k}` : `a ${k}`);

/** Lay `patch` over the settings and save them. What changed, by top-level key. */
export function patchSettings(patch: unknown): { changed: string[] } {
	if (!isObject(patch)) throw new Error('settings.patch takes an object of settings');
	for (const key of Object.keys(patch)) {
		const refused = REFUSED.find((r) => r.test(key));
		if (refused) throw new Error(`${key} can't be changed remotely: use ${refused.where}`);
	}
	const current = snapshot(getSettings()) as unknown as Record<string, Json>;
	const merged = mergePatch(current, patch, '') as Record<string, Json>;
	// A model entry's `keyId` sends that key to its `url`.
	assertNoNewKeyBindings(current, merged);
	const changed = Object.keys(patch).filter(
		(k) => JSON.stringify(merged[k]) !== JSON.stringify(current[k])
	);
	if (changed.length) {
		updateSettings(Object.fromEntries(changed.map((k) => [k, merged[k]])) as Partial<AppSettings>);
	}
	// Settings → Image, Music and Video generation ask a model they add what it can do; one added
	// here would otherwise stay unknown to the tools and the prompt until a
	// restart, and a video model would be tried after every one that is known.
	if (changed.includes('imageModels')) {
		void import('#lib/image/refreshCaps.ts')
			.then((m) => m.refreshMissingImageCaps())
			.catch((e) => console.warn('Image models were not asked what they can do:', e));
	}
	if (changed.includes('videoModels')) {
		void import('#lib/videogen/refreshCaps.ts')
			.then((m) => m.refreshMissingVideoCaps())
			.catch((e) => console.warn('Video models were not asked what they can do:', e));
	}
	if (changed.includes('musicModels')) {
		void import('#lib/music/refreshCaps.ts')
			.then((m) => m.refreshMissingMusicCaps())
			.catch((e) => console.warn('Music models were not asked what they can do:', e));
	}
	return { changed };
}
