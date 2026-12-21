/**
 * Saved inference servers: for each remote server the user has used, its
 * name, its API key, and per model the context size, vision support, the
 * reasoning caps a probe reported and the user's own reasoning choice
 * (`inferenceBackend.remoteServers`). The one place Settings keeps them, so
 * a value is entered once.
 *
 * Everything here is pure over an `InferenceBackendConfig`, returning a new
 * config, so a form that commits a whole config (Settings → Inference, the
 * setup wizard) folds a change in with the rest of its edit. The setters that
 * write the settings directly are in `stores/settings.ts` (`upsertServer`,
 * `recordFacts`, …); they call these. This module imports nothing from
 * `settings.ts` at run time, since the settings load path runs the migration.
 */
import { isOpenRouterUrl } from '#lib/openrouter.ts';
import type {
	InferenceBackendConfig,
	LegacyRemoteFields,
	RemoteProfile,
	RemoteReasoningCaps,
	SavedModelFacts,
	SavedServer
} from '#lib/stores/settings.ts';

/** How a context size or vision flag was learned. */
export type FactsHow = 'auto-probe' | 'pressed-probe' | 'manual';

/** What a probe or the user said about a model; an absent field says nothing. */
export interface FactsUpdate {
	contextSize?: number | null;
	vision?: boolean | null;
	/** From a probe only; one that reports none leaves the saved caps. */
	reasoningCaps?: RemoteReasoningCaps | null;
	/** The user's own choice for the model; only a `'manual'` update sets it. */
	thinking?: boolean | null;
	effort?: string | null;
}

/**
 * The key a server is saved under: trimmed, scheme and host lowercased, no
 * trailing `/` and no trailing `/v1`. The same rule as the Rust
 * `normalize_base_url`, so a URL the probe hands back finds its entry.
 */
export function serverKey(url: string): string {
	const trimmed = url.trim();
	if (!trimmed) return '';
	let s = trimmed;
	try {
		s = new URL(trimmed).href;
	} catch {
		// Not a URL yet (being typed); keep it as written.
	}
	s = s.replace(/\/+$/, '');
	if (s.endsWith('/v1')) s = s.slice(0, -3);
	return s.replace(/\/+$/, '');
}

/** The saved servers, without OpenRouter's hidden entry unless asked. */
export function listServers(
	cfg: Pick<InferenceBackendConfig, 'remoteServers'>,
	opts: { includeHidden?: boolean } = {}
): SavedServer[] {
	return (cfg.remoteServers ?? []).filter((s) => opts.includeHidden || !s.hidden);
}

export function findServer(
	cfg: Pick<InferenceBackendConfig, 'remoteServers'>,
	url: string
): SavedServer | undefined {
	const key = serverKey(url);
	if (!key) return undefined;
	return (cfg.remoteServers ?? []).find((s) => s.url === key);
}

/** What a server is called in a list: its name, else its host. */
export function serverLabel(s: SavedServer): string {
	if (s.name.trim()) return s.name.trim();
	try {
		return new URL(s.url).host || s.url;
	} catch {
		return s.url;
	}
}

/** What is saved about `modelId` on the server at `url`, or null. */
export function modelFacts(
	cfg: Pick<InferenceBackendConfig, 'remoteServers'>,
	url: string,
	modelId: string
): SavedModelFacts | null {
	if (!modelId) return null;
	return findServer(cfg, url)?.models[modelId] ?? null;
}

/** The model on `s` whose saved facts changed last, or null when none is saved. */
export function lastUsedModel(s: SavedServer): string | null {
	let best: string | null = null;
	let at = -Infinity;
	for (const [id, f] of Object.entries(s.models)) {
		if (f.updatedAt > at) {
			best = id;
			at = f.updatedAt;
		}
	}
	return best;
}

/** The API key saved for the server at `url`, or null. */
export function serverKeyId(
	cfg: Pick<InferenceBackendConfig, 'remoteServers'>,
	url: string
): string | null {
	return findServer(cfg, url)?.apiKeyId ?? null;
}

function newServer(key: string): SavedServer {
	return { url: key, name: '', apiKeyId: null, hidden: isOpenRouterUrl(key), models: {} };
}

/** `servers` with the entry for `key` replaced by `edit(entry)`, added when missing. */
function editServer(
	servers: SavedServer[],
	key: string,
	edit: (s: SavedServer) => SavedServer
): SavedServer[] {
	const i = servers.findIndex((s) => s.url === key);
	if (i < 0) return [...servers, edit(newServer(key))];
	const next = [...servers];
	next[i] = edit(servers[i]);
	return next;
}

type ServerPatch = Partial<Pick<SavedServer, 'name' | 'apiKeyId' | 'hidden'>>;

/** `cfg` with the server at `url` saved (added when new) and `patch` applied. */
export function withServer<C extends Pick<InferenceBackendConfig, 'remoteServers'>>(
	cfg: C,
	url: string,
	patch: ServerPatch = {}
): C {
	const key = serverKey(url);
	if (!key) return cfg;
	const existing = findServer(cfg, key);
	if (
		existing &&
		(Object.keys(patch) as (keyof ServerPatch)[]).every((k) => existing[k] === patch[k])
	) {
		return cfg;
	}
	return {
		...cfg,
		remoteServers: editServer(cfg.remoteServers ?? [], key, (s) => ({ ...s, ...patch }))
	};
}

export function withoutServer<C extends Pick<InferenceBackendConfig, 'remoteServers'>>(
	cfg: C,
	url: string
): C {
	const key = serverKey(url);
	return { ...cfg, remoteServers: (cfg.remoteServers ?? []).filter((s) => s.url !== key) };
}

export function withServerName<C extends Pick<InferenceBackendConfig, 'remoteServers'>>(
	cfg: C,
	url: string,
	name: string
): C {
	return withServer(cfg, url, { name: name.trim() });
}

export function withServerKey<C extends Pick<InferenceBackendConfig, 'remoteServers'>>(
	cfg: C,
	url: string,
	apiKeyId: string | null
): C {
	return withServer(cfg, url, { apiKeyId });
}

type Source = 'probe' | 'manual' | null;

const NO_FACTS: SavedModelFacts = {
	contextSize: null,
	contextSource: null,
	vision: null,
	visionSource: null,
	updatedAt: 0
};

/**
 * One field after an update: `[value, source]`, or null to leave it. A probe
 * that learned nothing (null) never clears a value, and an automatic probe
 * never replaces one the user set.
 */
function nextField<T>(
	value: T | null | undefined,
	saved: T | null,
	savedSource: Source,
	how: FactsHow
): [T | null, Source] | null {
	if (value === undefined) return null;
	if (how !== 'manual' && value === null) return null;
	if (how === 'auto-probe' && saved !== null && savedSource === 'manual') return null;
	return value === null ? [null, null] : [value, how === 'manual' ? 'manual' : 'probe'];
}

function sameFacts(a: SavedModelFacts, b: SavedModelFacts): boolean {
	return (
		a.contextSize === b.contextSize &&
		a.contextSource === b.contextSource &&
		a.vision === b.vision &&
		a.visionSource === b.visionSource &&
		(a.thinking ?? null) === (b.thinking ?? null) &&
		(a.effort ?? null) === (b.effort ?? null) &&
		JSON.stringify(a.reasoningCaps ?? null) === JSON.stringify(b.reasoningCaps ?? null)
	);
}

/**
 * `cfg` with what is known about `modelId` on `url` updated. Both kinds of
 * probe save their values as `'probe'`, the user's as `'manual'`. An
 * automatic probe leaves a field the user set alone; a pressed Probe and the
 * user's own entry always write. A probe that learned nothing (null) never
 * clears a saved value; the user clearing a field does.
 */
export function withFacts<C extends Pick<InferenceBackendConfig, 'remoteServers'>>(
	cfg: C,
	url: string,
	modelId: string,
	facts: FactsUpdate,
	how: FactsHow
): C {
	const key = serverKey(url);
	if (!key || !modelId) return cfg;
	const saved = findServer(cfg, key)?.models[modelId];
	const before = saved ?? NO_FACTS;
	const after = { ...before };
	const size =
		typeof facts.contextSize === 'number' && facts.contextSize <= 0 ? null : facts.contextSize;
	const context = nextField(size, before.contextSize, before.contextSource, how);
	if (context) [after.contextSize, after.contextSource] = context;
	const vision = nextField(facts.vision, before.vision, before.visionSource, how);
	if (vision) [after.vision, after.visionSource] = vision;
	if (how !== 'manual' && facts.reasoningCaps) after.reasoningCaps = facts.reasoningCaps;
	// Only the user chooses how a model reasons; a probe never resets it.
	if (how === 'manual' && facts.thinking !== undefined) after.thinking = facts.thinking;
	if (how === 'manual' && facts.effort !== undefined) after.effort = facts.effort || null;
	// A model used for the first time is saved even when nothing is known
	// about it, so the server lists it (some APIs report no size or vision).
	if (saved && sameFacts(after, before)) return cfg;
	after.updatedAt = Date.now();
	return {
		...cfg,
		remoteServers: editServer(cfg.remoteServers ?? [], key, (s) => ({
			...s,
			models: { ...s.models, [modelId]: after }
		}))
	};
}

/**
 * `cfg` with what a probe of `url` reported for each model already saved
 * there, not only the one picked: one Probe connection brings every saved
 * model's effort levels up to date. It counts as an automatic probe, so what
 * the user typed stays, and it saves no model that wasn't saved.
 */
export function withListedModels<C extends Pick<InferenceBackendConfig, 'remoteServers'>>(
	cfg: C,
	url: string,
	listed: readonly { id: string; facts: FactsUpdate }[]
): C {
	const saved = findServer(cfg, url)?.models ?? {};
	return listed.reduce(
		(next, m) => (m.id in saved ? withFacts(next, url, m.id, m.facts, 'auto-probe') : next),
		cfg
	);
}

export function withoutModel<C extends Pick<InferenceBackendConfig, 'remoteServers'>>(
	cfg: C,
	url: string,
	modelId: string
): C {
	const key = serverKey(url);
	const server = findServer(cfg, key);
	if (!server || !(modelId in server.models)) return cfg;
	return {
		...cfg,
		remoteServers: editServer(cfg.remoteServers ?? [], key, (s) => {
			const models = { ...s.models };
			delete models[modelId];
			return { ...s, models };
		})
	};
}

// --- Migration -------------------------------------------------------------

const LEGACY_KEYS = [
	'remoteServerUrls',
	'remoteApiKeyId',
	'remoteContextSize',
	'remoteVisionSupported'
] as const;

type WithLegacy = InferenceBackendConfig & Partial<LegacyRemoteFields>;
type LegacyProfile = RemoteProfile & Partial<Omit<LegacyRemoteFields, 'remoteServerUrls'>>;

function hasLegacy(o: object | undefined): boolean {
	return !!o && LEGACY_KEYS.some((k) => k in o);
}

/** Whether `cfg` still carries the fields `migrateLegacyRemote` moves or drops. */
export function hasLegacyRemote(cfg: InferenceBackendConfig): boolean {
	return (
		hasLegacy(cfg) ||
		'legacyRemote' in cfg ||
		hasLegacy(cfg.remoteProfiles?.generic) ||
		hasLegacy(cfg.remoteProfiles?.openrouter)
	);
}

/**
 * Move the old per-config remote fields into `remoteServers`: each URL in
 * `remoteServerUrls` becomes a server, and the active server and each remote
 * option's stashed profile bring their key and their model's context size and
 * vision. Moved sizes and vision count as typed by hand (the old settings
 * don't say which a probe filled), so automatic probes keep them. A value
 * already saved by hand wins. A `legacyRemote` copy an earlier build kept for
 * a manual rollback is dropped. A no-op without legacy fields.
 */
export function migrateLegacyRemote(input: InferenceBackendConfig): InferenceBackendConfig {
	if (!hasLegacyRemote(input)) return input;
	const old = input as WithLegacy;
	const profiles = old.remoteProfiles ?? {};
	let cfg: InferenceBackendConfig = { ...old, remoteServers: [...(old.remoteServers ?? [])] };

	const bring = (
		url: string | undefined,
		apiKeyId: string | null | undefined,
		modelId: string | undefined,
		contextSize: number | null | undefined,
		vision: boolean | null | undefined
	) => {
		if (!url || !serverKey(url)) return;
		cfg = withServer(cfg, url);
		if (apiKeyId && !findServer(cfg, url)?.apiKeyId) cfg = withServerKey(cfg, url, apiKeyId);
		if (!modelId) return;
		const saved = modelFacts(cfg, url, modelId);
		const facts: FactsUpdate = {};
		if (typeof contextSize === 'number' && contextSize > 0 && saved?.contextSource !== 'manual') {
			facts.contextSize = contextSize;
		}
		if (typeof vision === 'boolean' && saved?.visionSource !== 'manual') facts.vision = vision;
		cfg = withFacts(cfg, url, modelId, facts, 'manual');
	};

	for (const url of old.remoteServerUrls ?? []) bring(url, null, undefined, null, null);
	bring(
		old.remoteBaseUrl,
		old.remoteApiKeyId,
		old.remoteModelId,
		old.remoteContextSize,
		old.remoteVisionSupported
	);
	for (const p of [profiles.generic, profiles.openrouter] as (LegacyProfile | undefined)[]) {
		if (p) {
			bring(
				p.remoteBaseUrl,
				p.remoteApiKeyId,
				p.remoteModelId,
				p.remoteContextSize,
				p.remoteVisionSupported
			);
		}
	}

	const strip = <T extends object>(o: T): T => {
		const next = { ...o } as Record<string, unknown>;
		for (const k of LEGACY_KEYS) delete next[k];
		delete next.legacyRemote;
		return next as T;
	};
	cfg = strip(cfg);
	cfg.remoteProfiles = {
		...(profiles.generic ? { generic: strip(profiles.generic) } : {}),
		...(profiles.openrouter ? { openrouter: strip(profiles.openrouter) } : {})
	};
	return cfg;
}
