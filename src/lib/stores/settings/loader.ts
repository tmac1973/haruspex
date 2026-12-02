// Hydration and legacy field normalization when reading settings from storage.

import type { CameraConfig } from '#lib/ipc/gen/CameraConfig.ts';
import type { PeerConfig } from '#lib/ipc/gen/PeerConfig.ts';
import type { ProxyConfig } from '#lib/ipc/gen/ProxyConfig.ts';
import type { ToolChoice } from '#lib/ipc/gen/ToolChoice.ts';
import type { OpenRouterModel } from '#lib/openrouter.ts';
import { normalizeAlertConfig, normalizeCameraAlerts } from '#lib/camera/alertConfig.ts';
import { imageModelsFromFields, type LegacyImageFields } from '#lib/image/fields.ts';
import { videoModelsFromFields, type LegacyVideoFields } from '#lib/videogen/fields.ts';
import {
	migrateLegacyRemote,
	serverKeyId,
	withServer,
	withServerKey
} from '#lib/stores/savedServers.ts';
import {
	getOpenRouterCatalog,
	setOpenRouterCatalog
} from '#lib/stores/openrouterCatalog.svelte.ts';
import {
	booleanRecord,
	defaultSkills,
	jsonRecord,
	migrateTrustedRepos,
	type AppSettings,
	type GenerationServer,
	type InferenceBackendConfig,
	type IntegrationsConfig,
	type KvCacheQuant,
	type LegacyRemoteFields,
	type NotebookSettings,
	type SearchProxyConfig,
	type StoredApiKey
} from '#lib/stores/settings/types.ts';
import {
	DEFAULT_MCP_ACCESS,
	LEGACY_CHAT_MAX_ITERATIONS,
	LEGACY_CODE_MAX_ITERATIONS,
	LEGACY_MAX_RESPONSE_TOKENS_FILE_WRITE,
	LEGACY_SHELL_MAX_ITERATIONS,
	MIN_CONTEXT_SIZE,
	SETTINGS_KEY,
	clampStepLimit,
	defaultInferenceBackend,
	defaultProxy,
	defaultSearchProxy,
	defaultWatcherConfig,
	defaults
} from '#lib/stores/settings/defaults.ts';

export function normalizeServerUrl(url: string): string {
	return url.trim().replace(/\/+$/, '');
}

export function seedGenerationServers(
	s: Partial<AppSettings> & LegacyImageFields & LegacyVideoFields
): GenerationServer[] {
	const found: GenerationServer[] = [
		{ kind: 'comfyui', url: s.imageBackendBaseUrl ?? '', keyId: null },
		{ kind: 'lemonade', url: s.imageLemonadeBaseUrl ?? '', keyId: null },
		{
			kind: 'llama-toolchest',
			url: s.imageToolchestBaseUrl ?? '',
			keyId: s.imageToolchestApiKeyId ?? null
		},
		{
			kind: 'llama-toolchest',
			url: s.musicToolchestBaseUrl ?? '',
			keyId: s.musicToolchestApiKeyId ?? null
		},
		{
			kind: 'llama-toolchest',
			url: s.videoGenToolchestBaseUrl ?? '',
			keyId: s.videoGenToolchestApiKeyId ?? null
		},
		{ kind: 'ace-server', url: s.musicAceBaseUrl ?? '', keyId: null }
	];
	const out: GenerationServer[] = [];
	for (const f of found) {
		const url = normalizeServerUrl(f.url);
		if (url && !out.some((o) => o.kind === f.kind && o.url === url)) out.push({ ...f, url });
	}
	return out;
}

const TOOL_CHOICES: readonly ToolChoice[] = ['auto', 'bundled', 'system', 'custom'];

function storedFfmpegChoice(rest: Record<string, unknown>): ToolChoice {
	if (TOOL_CHOICES.includes(rest.videoFfmpegChoice as ToolChoice)) {
		return rest.videoFfmpegChoice as ToolChoice;
	}
	const set = (v: unknown) => typeof v === 'string' && v.trim() !== '';
	return set(rest.videoFfmpegPath) || set(rest.videoFfprobePath) ? 'custom' : 'auto';
}

function storedMeltChoice(rest: Record<string, unknown>): ToolChoice {
	if (TOOL_CHOICES.includes(rest.videoMeltChoice as ToolChoice)) {
		return rest.videoMeltChoice as ToolChoice;
	}
	return typeof rest.videoMeltPath === 'string' && rest.videoMeltPath.trim() !== ''
		? 'custom'
		: 'auto';
}

function storedCameras(value: unknown): CameraConfig[] {
	if (!Array.isArray(value)) return [];
	return value
		.filter(
			(c): c is CameraConfig =>
				!!c && typeof c === 'object' && typeof c.id === 'string' && !!c.source
		)
		.map((c) => ({
			...c,
			permission: c.permission ?? 'ask',
			ptz: c.ptz ?? 'none',
			onvif: c.onvif ?? null,
			watcher: { ...defaultWatcherConfig, ...(c.watcher ?? {}) },
			caps: c.caps ?? null,
			alerts: normalizeAlertConfig(c.alerts)
		}));
}

/**
 * One-time load migration for toggleable step limits. Untouched legacy defaults
 * (Code 40, Shell 40, Chat 10) migrate to the new defaults (Code/Shell off,
 * Chat on at 15), while any user-customized value stays enabled and clamped.
 */
function resolveLoadedStepLimits(rest: Record<string, unknown>, migrated: boolean) {
	const rawCode = rest.codeMaxIterations as number | undefined;
	const rawShell = (rest.shellMaxIterations ?? rest.codeMaxIterations) as number | undefined;
	const rawChat = rest.chatMaxIterations as number | undefined;
	const rawNb = (rest.notebooks as Partial<NotebookSettings> | undefined) ?? {};

	if (migrated) {
		return {
			codeMaxIterations: clampStepLimit(rawCode, defaults.codeMaxIterations),
			codeMaxIterationsEnabled:
				typeof rest.codeMaxIterationsEnabled === 'boolean'
					? rest.codeMaxIterationsEnabled
					: defaults.codeMaxIterationsEnabled,
			shellMaxIterations: clampStepLimit(rawShell, defaults.shellMaxIterations),
			shellMaxIterationsEnabled:
				typeof rest.shellMaxIterationsEnabled === 'boolean'
					? rest.shellMaxIterationsEnabled
					: defaults.shellMaxIterationsEnabled,
			chatMaxIterations: clampStepLimit(rawChat, defaults.chatMaxIterations),
			chatMaxIterationsEnabled:
				typeof rest.chatMaxIterationsEnabled === 'boolean'
					? rest.chatMaxIterationsEnabled
					: defaults.chatMaxIterationsEnabled,
			notebooks: {
				...defaults.notebooks,
				...rawNb,
				chatMaxIterations: clampStepLimit(
					rawNb.chatMaxIterations,
					defaults.notebooks.chatMaxIterations
				),
				chatMaxIterationsEnabled:
					typeof rawNb.chatMaxIterationsEnabled === 'boolean'
						? rawNb.chatMaxIterationsEnabled
						: defaults.notebooks.chatMaxIterationsEnabled
			},
			stepLimitsMigrated: true
		};
	}

	const codeUntouched = rawCode === undefined || rawCode === LEGACY_CODE_MAX_ITERATIONS;
	const shellUntouched = rawShell === undefined || rawShell === LEGACY_SHELL_MAX_ITERATIONS;
	const chatUntouched = rawChat === undefined || rawChat === LEGACY_CHAT_MAX_ITERATIONS;

	return {
		codeMaxIterations: codeUntouched
			? defaults.codeMaxIterations
			: clampStepLimit(rawCode, defaults.codeMaxIterations),
		codeMaxIterationsEnabled: !codeUntouched,
		shellMaxIterations: shellUntouched
			? defaults.shellMaxIterations
			: clampStepLimit(rawShell, defaults.shellMaxIterations),
		shellMaxIterationsEnabled: !shellUntouched,
		chatMaxIterations: chatUntouched
			? defaults.chatMaxIterations
			: clampStepLimit(rawChat, defaults.chatMaxIterations),
		chatMaxIterationsEnabled: true,
		notebooks: {
			...defaults.notebooks,
			...rawNb,
			chatMaxIterations: clampStepLimit(
				rawNb.chatMaxIterations,
				defaults.notebooks.chatMaxIterations
			),
			chatMaxIterationsEnabled:
				typeof rawNb.chatMaxIterationsEnabled === 'boolean' ? rawNb.chatMaxIterationsEnabled : true
		},
		stepLimitsMigrated: true
	};
}

export function load(): AppSettings {
	try {
		const raw = localStorage.getItem(SETTINGS_KEY);
		if (raw) {
			const parsed = JSON.parse(raw);
			// Deep-merge the inference backend sub-object so upgrading
			// users don't lose their other settings when we add new
			// fields to InferenceBackendConfig.
			const {
				openrouterCatalog: legacyCatalog,
				openrouterCatalogAt: legacyCatalogAt,
				...storedInference
			} = (parsed.inferenceBackend ?? {}) as Partial<InferenceBackendConfig> & {
				openrouterCatalog?: OpenRouterModel[] | null;
				openrouterCatalogAt?: number | null;
			};
			let mergedInference: InferenceBackendConfig = {
				...defaultInferenceBackend,
				...storedInference
			};
			// The OpenRouter catalog used to be cached in here, so every save
			// wrote a few hundred KB. It has its own store now; hand an old
			// copy over rather than refetching, and the next save drops it.
			if (Array.isArray(legacyCatalog) && getOpenRouterCatalog() === null) {
				setOpenRouterCatalog(legacyCatalog, legacyCatalogAt ?? 0);
			}
			// Migrate a legacy inline remoteApiKey into the key store. If
			// the user had a key saved before the key-store refactor and the
			// active server has no key yet, create a "Migrated" entry and wire
			// it up so the backend keeps working without re-entry.
			const parsedApiKeys: StoredApiKey[] = parsed.apiKeys ?? [];
			let apiKeys = parsedApiKeys;
			const legacyKeyId = (mergedInference as Partial<LegacyRemoteFields>).remoteApiKeyId;
			const activeKeyId =
				legacyKeyId ?? serverKeyId(mergedInference, mergedInference.remoteBaseUrl);
			if (mergedInference.remoteApiKey && !activeKeyId && mergedInference.remoteBaseUrl) {
				const migratedId = `key_migrated_${Date.now().toString(36)}`;
				apiKeys = [
					...parsedApiKeys,
					{ id: migratedId, name: 'Migrated', value: mergedInference.remoteApiKey }
				];
				mergedInference = withServerKey(mergedInference, mergedInference.remoteBaseUrl, migratedId);
			}
			// The per-config URL list, key, context and vision move into the
			// saved-server list; then the active server is always in it, so
			// list readers (the Jobs tab's server menu) see it.
			mergedInference = migrateLegacyRemote(mergedInference);
			if (mergedInference.remoteBaseUrl) {
				mergedInference = withServer(mergedInference, mergedInference.remoteBaseUrl);
			}
			// Deep-merge integrations so upgrading users keep their
			// other settings when new integration types are added.
			const parsedIntegrations = (parsed.integrations ?? {}) as Partial<IntegrationsConfig>;
			const mergedIntegrations: IntegrationsConfig = {
				email: {
					accounts: parsedIntegrations.email?.accounts ?? []
				},
				mcp: {
					// `addonProjects` and `access` arrived after servers were already
					// stored, and settings are parsed here rather than through Rust's
					// serde defaults — so they are filled in once, here, instead of
					// every reader having to remember they might be absent.
					servers: (parsedIntegrations.mcp?.servers ?? []).map((server) => ({
						...server,
						addonProjects: server.addonProjects ?? [],
						access: { ...DEFAULT_MCP_ACCESS, ...(server.access ?? {}) }
					}))
				},
				dav: {
					accounts: parsedIntegrations.dav?.accounts ?? []
				}
			};
			const storedProxy: ProxyConfig = {
				...defaultProxy,
				...(parsed.proxy ?? {})
			};
			// One proxy used to cover everything, though it was meant for
			// search. Installs from before the split move it to the search
			// proxy and leave the network proxy off (its URL kept, for a
			// user who did mean it for everything to switch back on).
			const splitNow = parsed.searchProxy === undefined && storedProxy.mode === 'manual';
			const mergedProxy: ProxyConfig = splitNow ? { ...storedProxy, mode: 'none' } : storedProxy;
			const mergedSearchProxy: SearchProxyConfig = splitNow
				? { mode: 'manual', url: storedProxy.url, bypass: storedProxy.bypass }
				: { ...defaultSearchProxy, ...(parsed.searchProxy ?? {}) };
			// Effort used to be OpenRouter-only, stored inside the backend
			// config. One selector now covers every backend that publishes
			// levels, so adopt the old value rather than silently resetting an
			// OpenRouter user to their model's default.
			//
			// A stored `null` is ambiguous — it means both "never touched" and
			// "chose Model default" — so `reasoningEffortDefaulted` marks which
			// installs have already seen the `medium` default. Installs that
			// predate the flag and hold no level adopt it once; a level the
			// user actually picked (including `null` after this migration) is
			// left alone.
			const storedEffort: string | null =
				parsed.reasoningEffort ?? mergedInference.openrouterReasoningEffort ?? null;
			const alreadyDefaulted = parsed.reasoningEffortDefaulted === true;
			const reasoningEffort =
				alreadyDefaulted || storedEffort !== null ? storedEffort : defaults.reasoningEffort;
			// Installs still sitting on the old file-write ceiling adopt the new
			// one, once. A user who deliberately picks 32768 AFTER this ships
			// keeps it, because the flag is already set by then.
			const fileWriteDefaulted = parsed.maxResponseTokensFileWriteDefaulted === true;
			const storedFileWrite = parsed.maxResponseTokensFileWrite;
			const maxResponseTokensFileWrite =
				!fileWriteDefaulted && storedFileWrite === LEGACY_MAX_RESPONSE_TOKENS_FILE_WRITE
					? defaults.maxResponseTokensFileWrite
					: (storedFileWrite ?? defaults.maxResponseTokensFileWrite);
			// The Shell's Code mode became Full access, and its default was
			// renamed with it; an install that had turned it on keeps it on.
			// Settings → Video generation's single-instance fields seed the list
			// once, then go.
			const {
				shellCodeModeDefault,
				videoGenBackendKind,
				videoGenToolchestBaseUrl,
				videoGenToolchestApiKeyId,
				videoGenToolchestModelId,
				...rest
			} = parsed;
			// Specialists were removed; an old list is dropped on the next save.
			delete rest.specialists;
			const shellFullAccessDefault: boolean =
				rest.shellFullAccessDefault ??
				(typeof shellCodeModeDefault === 'boolean'
					? shellCodeModeDefault
					: defaults.shellFullAccessDefault);
			// 8K and 16K were offered once and could not hold a first message;
			// an install still on one moves to the smallest size that can.
			const contextSize =
				typeof rest.contextSize === 'number' && rest.contextSize < MIN_CONTEXT_SIZE
					? MIN_CONTEXT_SIZE
					: (rest.contextSize ?? defaults.contextSize);
			const kvCacheQuant: KvCacheQuant =
				rest.kvCacheQuant === 'q4_0' || rest.kvCacheQuant === 'q8_0' || rest.kvCacheQuant === 'f16'
					? rest.kvCacheQuant
					: defaults.kvCacheQuant;
			// One additional system prompt used to cover Chat and Code; each
			// now has its own, and both start from the old one. The Shell's
			// step limit was Settings → Code's until it got its own.
			const codeCustomSystemPrompt: string =
				rest.codeCustomSystemPrompt ?? rest.customSystemPrompt ?? defaults.codeCustomSystemPrompt;
			const stepLimits = resolveLoadedStepLimits(rest, parsed.stepLimitsMigrated === true);
			return {
				...defaults,
				...rest,
				contextSize,
				kvCacheQuant,
				codeCustomSystemPrompt,
				shellFullAccessDefault,
				reasoningEffort,
				reasoningEffortDefaulted: true,
				maxResponseTokensFileWrite,
				maxResponseTokensFileWriteDefaulted: true,
				inferenceBackend: mergedInference,
				apiKeys,
				integrations: mergedIntegrations,
				...stepLimits,
				proxy: mergedProxy,
				searchProxy: mergedSearchProxy,
				generationServers: Array.isArray(rest.generationServers)
					? rest.generationServers
					: seedGenerationServers(parsed),
				imageModels: Array.isArray(rest.imageModels)
					? rest.imageModels
					: imageModelsFromFields(rest as LegacyImageFields),
				videoModels: Array.isArray(rest.videoModels)
					? rest.videoModels
					: videoModelsFromFields({
							videoGenBackendKind,
							videoGenToolchestBaseUrl,
							videoGenToolchestApiKeyId,
							videoGenToolchestModelId
						}),
				imageUpscalers: Array.isArray(rest.imageUpscalers) ? rest.imageUpscalers : [],
				videoUpscalers: Array.isArray(rest.videoUpscalers) ? rest.videoUpscalers : [],
				upscalersSeeded: {
					image: rest.upscalersSeeded?.image === true,
					video: rest.upscalersSeeded?.video === true
				},
				codeHelpers: booleanRecord(rest.codeHelpers),
				codeHelperConfig: jsonRecord(rest.codeHelperConfig),
				cameras: storedCameras(rest.cameras),
				cameraAlerts: normalizeCameraAlerts(rest.cameraAlerts),
				videoFfmpegChoice: storedFfmpegChoice(rest),
				videoMeltChoice: storedMeltChoice(rest),
				videoEditor: rest.videoEditor === 'kdenlive' ? 'kdenlive' : 'shotcut',
				cameraTrustedServers: Array.isArray(rest.cameraTrustedServers)
					? rest.cameraTrustedServers.filter((u: unknown) => typeof u === 'string')
					: [],
				peers: storedPeers(rest.peers),
				refusedPeers: Array.isArray(rest.refusedPeers)
					? rest.refusedPeers.filter((id: unknown) => typeof id === 'string')
					: [],
				cameraEventRetentionDays:
					typeof rest.cameraEventRetentionDays === 'number' && rest.cameraEventRetentionDays >= 1
						? rest.cameraEventRetentionDays
						: defaults.cameraEventRetentionDays,
				skills: {
					...defaultSkills,
					...(parsed.skills ?? {}),
					trustedRepos: migrateTrustedRepos(parsed.skills?.trustedRepos ?? {})
				}
			};
		}
	} catch {
		// ignore
	}
	return { ...defaults };
}

/** The trusted computers as stored, dropping any entry missing a field Rust needs. */
function storedPeers(value: unknown): PeerConfig[] {
	if (!Array.isArray(value)) return [];
	return value.filter(
		(p): p is PeerConfig =>
			typeof p === 'object' &&
			p !== null &&
			typeof p.instanceId === 'string' &&
			typeof p.name === 'string' &&
			typeof p.address === 'string' &&
			typeof p.port === 'number' &&
			typeof p.fingerprint === 'string' &&
			(p.auth === 'trusted' || p.auth === 'token')
	);
}
