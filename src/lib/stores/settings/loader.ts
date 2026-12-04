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

function loadInferenceAndKeys(parsed: Record<string, unknown>): {
	inferenceBackend: InferenceBackendConfig;
	apiKeys: StoredApiKey[];
} {
	const {
		openrouterCatalog: legacyCatalog,
		openrouterCatalogAt: legacyCatalogAt,
		...storedInference
	} = (parsed.inferenceBackend ?? {}) as Partial<InferenceBackendConfig> & {
		openrouterCatalog?: OpenRouterModel[] | null;
		openrouterCatalogAt?: number | null;
	};
	let merged: InferenceBackendConfig = { ...defaultInferenceBackend, ...storedInference };
	if (Array.isArray(legacyCatalog) && getOpenRouterCatalog() === null) {
		setOpenRouterCatalog(legacyCatalog, legacyCatalogAt ?? 0);
	}
	const parsedApiKeys: StoredApiKey[] = (parsed.apiKeys as StoredApiKey[] | undefined) ?? [];
	let apiKeys = parsedApiKeys;
	const legacyKeyId = (merged as Partial<LegacyRemoteFields>).remoteApiKeyId;
	const activeKeyId = legacyKeyId ?? serverKeyId(merged, merged.remoteBaseUrl);
	if (merged.remoteApiKey && !activeKeyId && merged.remoteBaseUrl) {
		const migratedId = `key_migrated_${Date.now().toString(36)}`;
		apiKeys = [...parsedApiKeys, { id: migratedId, name: 'Migrated', value: merged.remoteApiKey }];
		merged = withServerKey(merged, merged.remoteBaseUrl, migratedId);
	}
	merged = migrateLegacyRemote(merged);
	if (merged.remoteBaseUrl) merged = withServer(merged, merged.remoteBaseUrl);
	return { inferenceBackend: merged, apiKeys };
}

function loadIntegrations(raw: unknown): IntegrationsConfig {
	const parsed = (raw ?? {}) as Partial<IntegrationsConfig>;
	return {
		email: { accounts: parsed.email?.accounts ?? [] },
		mcp: {
			servers: (parsed.mcp?.servers ?? []).map((server) => ({
				...server,
				addonProjects: server.addonProjects ?? [],
				access: { ...DEFAULT_MCP_ACCESS, ...(server.access ?? {}) }
			})),
			alwaysAllow: parsed.mcp?.alwaysAllow ?? []
		},
		dav: { accounts: parsed.dav?.accounts ?? [] }
	};
}

function loadProxyConfigs(parsed: Record<string, unknown>): {
	proxy: ProxyConfig;
	searchProxy: SearchProxyConfig;
} {
	const storedProxy: ProxyConfig = {
		...defaultProxy,
		...((parsed.proxy ?? {}) as Partial<ProxyConfig>)
	};
	const splitNow = parsed.searchProxy === undefined && storedProxy.mode === 'manual';
	const proxy: ProxyConfig = splitNow ? { ...storedProxy, mode: 'none' } : storedProxy;
	const searchProxy: SearchProxyConfig = splitNow
		? { mode: 'manual', url: storedProxy.url, bypass: storedProxy.bypass }
		: { ...defaultSearchProxy, ...((parsed.searchProxy ?? {}) as Partial<SearchProxyConfig>) };
	return { proxy, searchProxy };
}

function resolveReasoningAndFileWrite(
	parsed: Record<string, unknown>,
	inferenceBackend: InferenceBackendConfig
) {
	const storedEffort =
		(parsed.reasoningEffort as string | null | undefined) ??
		inferenceBackend.openrouterReasoningEffort ??
		null;
	const reasoningEffort =
		parsed.reasoningEffortDefaulted === true || storedEffort !== null
			? storedEffort
			: defaults.reasoningEffort;
	const storedFileWrite = parsed.maxResponseTokensFileWrite as number | undefined;
	const maxResponseTokensFileWrite =
		parsed.maxResponseTokensFileWriteDefaulted !== true &&
		storedFileWrite === LEGACY_MAX_RESPONSE_TOKENS_FILE_WRITE
			? defaults.maxResponseTokensFileWrite
			: (storedFileWrite ?? defaults.maxResponseTokensFileWrite);
	return {
		reasoningEffort,
		reasoningEffortDefaulted: true,
		maxResponseTokensFileWrite,
		maxResponseTokensFileWriteDefaulted: true
	};
}

function loadScalarMigrations(
	rest: Record<string, unknown>,
	parsed: Record<string, unknown>,
	inferenceBackend: InferenceBackendConfig,
	shellCodeModeDefault: unknown
) {
	const shellFullAccessDefault =
		(rest.shellFullAccessDefault as boolean | undefined) ??
		(typeof shellCodeModeDefault === 'boolean'
			? shellCodeModeDefault
			: defaults.shellFullAccessDefault);
	const contextSize =
		typeof rest.contextSize === 'number' && rest.contextSize < MIN_CONTEXT_SIZE
			? MIN_CONTEXT_SIZE
			: ((rest.contextSize as number | undefined) ?? defaults.contextSize);
	const kvCacheQuant: KvCacheQuant =
		rest.kvCacheQuant === 'q4_0' || rest.kvCacheQuant === 'q8_0' || rest.kvCacheQuant === 'f16'
			? rest.kvCacheQuant
			: defaults.kvCacheQuant;
	const codeCustomSystemPrompt =
		(rest.codeCustomSystemPrompt as string | undefined) ??
		(rest.customSystemPrompt as string | undefined) ??
		defaults.codeCustomSystemPrompt;
	return {
		contextSize,
		kvCacheQuant,
		codeCustomSystemPrompt,
		shellFullAccessDefault,
		...resolveReasoningAndFileWrite(parsed, inferenceBackend),
		...resolveLoadedStepLimits(rest, parsed.stepLimitsMigrated === true)
	};
}

function stringList(value: unknown): string[] {
	return Array.isArray(value) ? value.filter((x): x is string => typeof x === 'string') : [];
}

function loadMediaAndCollections(
	rest: Record<string, unknown>,
	parsed: Record<string, unknown>,
	legacyVideo: {
		videoGenBackendKind?: unknown;
		videoGenToolchestBaseUrl?: unknown;
		videoGenToolchestApiKeyId?: unknown;
		videoGenToolchestModelId?: unknown;
	}
) {
	const upscalersSeeded = rest.upscalersSeeded as { image?: boolean; video?: boolean } | undefined;
	const skillsRaw = (parsed.skills ?? {}) as Partial<AppSettings['skills']>;
	return {
		generationServers: Array.isArray(rest.generationServers)
			? rest.generationServers
			: seedGenerationServers(parsed),
		imageModels: Array.isArray(rest.imageModels)
			? rest.imageModels
			: imageModelsFromFields(rest as LegacyImageFields),
		videoModels: Array.isArray(rest.videoModels)
			? rest.videoModels
			: videoModelsFromFields(legacyVideo as LegacyVideoFields),
		imageUpscalers: Array.isArray(rest.imageUpscalers) ? rest.imageUpscalers : [],
		videoUpscalers: Array.isArray(rest.videoUpscalers) ? rest.videoUpscalers : [],
		upscalersSeeded: {
			image: upscalersSeeded?.image === true,
			video: upscalersSeeded?.video === true
		},
		codeHelpers: booleanRecord(rest.codeHelpers),
		codeHelperConfig: jsonRecord(rest.codeHelperConfig),
		cameras: storedCameras(rest.cameras),
		cameraAlerts: normalizeCameraAlerts(rest.cameraAlerts),
		videoFfmpegChoice: storedFfmpegChoice(rest),
		videoMeltChoice: storedMeltChoice(rest),
		videoEditor: (rest.videoEditor === 'kdenlive' ? 'kdenlive' : 'shotcut') as
			'kdenlive' | 'shotcut',
		cameraTrustedServers: stringList(rest.cameraTrustedServers),
		peers: storedPeers(rest.peers),
		refusedPeers: stringList(rest.refusedPeers),
		cameraEventRetentionDays:
			typeof rest.cameraEventRetentionDays === 'number' && rest.cameraEventRetentionDays >= 1
				? rest.cameraEventRetentionDays
				: defaults.cameraEventRetentionDays,
		skills: {
			...defaultSkills,
			...skillsRaw,
			trustedRepos: migrateTrustedRepos(skillsRaw.trustedRepos ?? {})
		}
	};
}

export function load(): AppSettings {
	try {
		const raw = localStorage.getItem(SETTINGS_KEY);
		if (!raw) return { ...defaults };
		const parsed = JSON.parse(raw) as Record<string, unknown>;
		const { inferenceBackend, apiKeys } = loadInferenceAndKeys(parsed);
		const integrations = loadIntegrations(parsed.integrations);
		const { proxy, searchProxy } = loadProxyConfigs(parsed);
		const {
			shellCodeModeDefault,
			videoGenBackendKind,
			videoGenToolchestBaseUrl,
			videoGenToolchestApiKeyId,
			videoGenToolchestModelId,
			...rest
		} = parsed;
		delete rest.specialists;
		return {
			...defaults,
			...rest,
			...loadScalarMigrations(rest, parsed, inferenceBackend, shellCodeModeDefault),
			inferenceBackend,
			apiKeys,
			integrations,
			proxy,
			searchProxy,
			...loadMediaAndCollections(rest, parsed, {
				videoGenBackendKind,
				videoGenToolchestBaseUrl,
				videoGenToolchestApiKeyId,
				videoGenToolchestModelId
			})
		} as AppSettings;
	} catch {
		return { ...defaults };
	}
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
