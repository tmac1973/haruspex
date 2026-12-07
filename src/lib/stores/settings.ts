// App settings — persisted to localStorage, and through persist.ts to a file
// every build shares

import { getCurrentWebview } from '@tauri-apps/api/webview';
import { createSubscriber } from 'svelte/reactivity';
import { clampInt } from '#lib/utils/clampInt.ts';
import { snapshot } from '#lib/utils/snapshot.ts';
import type { ToolChoice } from '#lib/ipc/gen/ToolChoice.ts';
import type { OpenRouterModel, OpenRouterKeyStatus } from '#lib/openrouter.ts';
// Type-only import — descriptor.ts imports this module's runtime values, so
// keeping this side type-only avoids a circular runtime dependency.
import type { BackendDescriptor, EffortCaps } from '#lib/inference/descriptor.ts';

import type { EmailAccount } from '#lib/ipc/gen/EmailAccount.ts';
import type { McpServerAccess } from '#lib/ipc/gen/McpServerAccess.ts';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import type { ImageModelEntry } from '#lib/image/types.ts';
import type { VideoModelEntry } from '#lib/videogen/types.ts';
import type { UpscalerEntry } from '#lib/upscale/types.ts';
import { videoModelsFromFields, type LegacyVideoFields } from '#lib/videogen/fields.ts';
import {
	LEGACY_IMAGE_FIELDS,
	imageModelsFromFields,
	type LegacyImageFields
} from '#lib/image/fields.ts';
import type { MusicBackendKind } from '#lib/music/types.ts';
import type { VideoPreset } from '#lib/video/types.ts';
import type { Format } from '#lib/ipc/gen/Format.ts';
import type { DavAccount } from '#lib/ipc/gen/DavAccount.ts';
import type { CameraConfig } from '#lib/ipc/gen/CameraConfig.ts';
import type { PeerConfig } from '#lib/ipc/gen/PeerConfig.ts';
import type { WatcherConfig } from '#lib/ipc/gen/WatcherConfig.ts';
import {
	defaultCameraAlerts,
	normalizeAlertConfig,
	normalizeCameraAlerts,
	type CameraAlertsSettings
} from '#lib/camera/alertConfig.ts';
import type { EmailProvider } from '#lib/ipc/gen/EmailProvider.ts';
import type { ProxyConfig } from '#lib/ipc/gen/ProxyConfig.ts';
import type { SandboxNetAccess } from '#lib/ipc/gen/SandboxNetAccess.ts';
import { apiKeyProblem, rememberedApiKey, type ApiKeyProblem } from '#lib/stores/apiKeyMemory.ts';
import { persistItem } from '#lib/persist.ts';
import {
	hasLegacyRemote,
	migrateLegacyRemote,
	serverKeyId,
	withFacts,
	withoutModel,
	withoutServer,
	withServer,
	withServerKey,
	withServerName,
	type FactsHow,
	type FactsUpdate
} from '#lib/stores/savedServers.ts';
import {
	getOpenRouterCatalog,
	setOpenRouterCatalog
} from '#lib/stores/openrouterCatalog.svelte.ts';
import type { TlsMode } from '#lib/ipc/gen/TlsMode.ts';
import type { ShellSelection } from '#lib/ipc/gen/ShellSelection.ts';

export type ResponseFormat = 'minimal' | 'standard' | 'rich';
export type ThemeMode = 'system' | 'light' | 'dark';
export type AccentColor = 'teal' | 'amber' | 'violet' | 'blue';
export type SearchProvider = 'auto' | 'duckduckgo' | 'brave' | 'searxng' | 'browser';
export type KvCacheQuant = 'q4_0' | 'q8_0' | 'f16';

/**
 * A named API key in the shared key store. Keys are referenced by `id` from
 * inference backends and per-job model overrides, so updating a key here
 * propagates everywhere it's used. The `name` is a user-defined label
 * (e.g. "OpenRouter personal", "Work vLLM"); `value` is the actual token.
 */
export interface StoredApiKey {
	id: string;
	name: string;
	/** Inline only where no secret store works; otherwise empty, with the key
	 *  kept under `apikey:<id>` and `stored` set. */
	value: string;
	stored?: boolean;
}

/**
 * Which inference backend Haruspex is using.
 *
 * - `local`: the default — Haruspex spawns its own llama-server sidecar
 *   on port 8765 and manages model lifecycle itself. All existing users
 *   upgrade to this mode automatically.
 * - `remote`: the user has configured an external OpenAI-compatible
 *   server (llama-toolchest, LM Studio, Lemonade, Ollama, vLLM, TGI,
 *   their own llama.cpp deployment, etc.). The local sidecar does not
 *   spawn; chat completions route to `remoteBaseUrl`.
 */
export type InferenceMode = 'local' | 'remote';

/**
 * Which backend shape the probe detected. Drives UI labels and lets us
 * surface backend-specific affordances (e.g. llama-toolchest model
 * activation). `null` means the probe hasn't run yet or it failed.
 */
export type InferenceBackendKind =
	'llama-toolchest' | 'llama-server' | 'openai-compat' | 'ollama' | 'bedrock' | 'openrouter' | null;

/**
 * Recommended sampling parameters discovered from a remote backend. Every
 * field is optional — only what the model card / server actually specifies
 * is filled in; the client falls back to its built-in defaults for the
 * rest. Mirrors the Rust `SamplingParams` probe struct.
 */
export interface RemoteSamplingParams {
	temperature?: number;
	top_p?: number;
	top_k?: number;
	min_p?: number;
	presence_penalty?: number;
}

/** A named sampling preset (e.g. "thinking", "non-thinking", "thinking-coding"). */
export interface RemoteSamplingPreset extends RemoteSamplingParams {
	name: string;
	label?: string;
}

/** A model's recommended sampling: a resolved default plus named presets. */
export interface RemoteSamplingCaps {
	default: RemoteSamplingParams;
	presets: RemoteSamplingPreset[];
	/** Where the recommendation came from, e.g. "readme" or "generation_config.json". */
	source?: string | null;
}

/**
 * How a remote model exposes its reasoning / "thinking" mode. `toggle`
 * names the mechanism (`chat_template_kwargs` for Qwen-style
 * `enable_thinking`, `reasoning_effort`, or `none`); `kwarg` is the exact
 * key when the mechanism is chat_template_kwargs.
 */
export interface RemoteReasoningCaps {
	supported: boolean;
	default_enabled: boolean;
	toggle: string;
	kwarg?: string | null;
	/**
	 * The effort levels this model's template accepts, when the server
	 * enumerates them. Absent means the server named a mechanism without
	 * saying what it takes — the client must not guess, because an unknown
	 * value is a raised template exception, not a degraded response.
	 */
	effort_levels?: string[] | null;
	/** What the model does when no effort is sent. */
	default_effort?: string | null;
}

export interface InferenceBackendConfig {
	mode: InferenceMode;
	/** Normalized base URL of the remote server (no trailing slash, no /v1 suffix). */
	remoteBaseUrl: string;
	/**
	 * Every remote server the user has used: its name, its API key, and each
	 * model's context size and vision. The active server's entry is the one
	 * whose `url` is `serverKey(remoteBaseUrl)`. See `stores/savedServers.ts`.
	 */
	remoteServers: SavedServer[];
	/**
	 * Legacy inline Bearer token, from before the API key store. Read only as
	 * a fallback when the active server has no key; blank once moved.
	 */
	remoteApiKey: string;
	/** Model ID to include in chat completion requests when in remote mode. */
	remoteModelId: string;
	/** Backend kind recorded from the last successful probe. */
	remoteBackendKind: InferenceBackendKind;
	/**
	 * The engine behind a toolchest (`'vllm'`, `'llama.cpp'`), as its status
	 * names it: `'llama-toolchest'` is the management API both share. Null
	 * for other backends and for a toolchest that doesn't say. Display only.
	 */
	remoteEngine?: string | null;
	/**
	 * Recommended sampling discovered for the selected remote model. Only
	 * llama-toolchest reports this; `null` for every other backend (and
	 * before the first probe), in which case the built-in `SAMPLING_PROFILES`
	 * apply. Gated on `remoteBackendKind === 'llama-toolchest'` at read time.
	 */
	remoteSampling: RemoteSamplingCaps | null;
	/**
	 * Reasoning-mode capability discovered for the selected remote model.
	 * Only llama-toolchest reports this; `null` otherwise, in which case the
	 * client assumes Qwen-style `enable_thinking`.
	 */
	remoteReasoning: RemoteReasoningCaps | null;
	/**
	 * Parallel sequence-slot count the toolchest server runs the selected
	 * model with. Stored only for display in the "Detected capabilities"
	 * readout; the behavioral effect is folded into `allowParallelInference`
	 * at probe time. `null` for non-toolchest backends.
	 */
	remoteParallel: number | null;
	/**
	 * Remote-mode opt-in: skip the app's inference queue and let chat +
	 * job turns run in parallel against the remote server. Only safe when
	 * the server actually serves concurrent requests (vLLM, llama-server
	 * launched with `-np N`, hosted APIs). For single-slot servers
	 * leaving this off avoids HTTP-level head-of-line blocking with no
	 * "queued" indicator. Local mode always serializes regardless.
	 */
	allowParallelInference: boolean;
	/** Cached OpenRouter key status (`GET /api/v1/key`). `null` when unchecked. */
	openrouterKeyStatus: OpenRouterKeyStatus | null;
	/** Epoch ms of the last key-status fetch. `null` when never checked. */
	openrouterKeyStatusAt: number | null;
	/**
	 * @deprecated Superseded by the top-level `reasoningEffort` setting, which
	 * covers every backend that publishes levels rather than OpenRouter alone.
	 * Read only by `load()`, which migrates it forward; nothing writes it and
	 * no request path consults it. Remove a release after the migration ships.
	 */
	openrouterReasoningEffort: string | null;
	/**
	 * The generic Remote and the OpenRouter options share the `remote*` fields
	 * above, which hold whichever was used last. Switching between them stores
	 * the outgoing one here and restores the incoming one, so each keeps its own
	 * server, key and model. See `stores/remoteProfiles.ts`.
	 */
	remoteProfiles: RemoteProfiles;
}

/** What is known about one model on a saved server. */
export interface SavedModelFacts {
	contextSize: number | null;
	/** `'manual'` when the user typed it; an automatic probe leaves it alone. */
	contextSource: 'probe' | 'manual' | null;
	vision: boolean | null;
	visionSource: 'probe' | 'manual' | null;
	/** Epoch ms of the last change. */
	updatedAt: number;
}

/** A remote inference server the user has used. */
export interface SavedServer {
	/** Normalized base URL (`serverKey`); the entry's identity. */
	url: string;
	/** What lists call it; '' shows the host. */
	name: string;
	/** The key in Settings → API keys sent to this server, or none. */
	apiKeyId: string | null;
	/** True only for OpenRouter's entry, which has its own option and pickers. */
	hidden: boolean;
	/** By model id. */
	models: Record<string, SavedModelFacts>;
}

/** The per-config remote fields `remoteServers` replaced. */
export interface LegacyRemoteFields {
	remoteServerUrls: string[];
	remoteApiKeyId: string | null;
	remoteContextSize: number | null;
	remoteVisionSupported: boolean | null;
}

/** The `remote*` fields that belong to one remote option rather than to both. */
export type RemoteProfile = Pick<
	InferenceBackendConfig,
	| 'remoteBaseUrl'
	| 'remoteApiKey'
	| 'remoteModelId'
	| 'remoteBackendKind'
	| 'remoteEngine'
	| 'remoteSampling'
	| 'remoteReasoning'
	| 'remoteParallel'
	| 'allowParallelInference'
>;

export interface RemoteProfiles {
	generic?: RemoteProfile;
	openrouter?: RemoteProfile;
}

/**
 * Email provider presets we ship built-in. "custom" is the escape
 * hatch — the user types their own IMAP/SMTP hostnames.
 *
 * Aliases of the ts-rs-generated `EmailProvider` / `TlsMode` enums so
 * the Rust side stays the single source of truth for the wire shape.
 */
export type EmailProviderId = EmailProvider;
export type EmailTlsMode = TlsMode;

/**
 * A single configured email account — the ts-rs-generated mirror of the
 * Rust `EmailAccount` struct (camelCase-serialized), re-exported so the
 * entire object roundtrips through `invoke` without translation.
 *
 * The password lives in the system keychain where there is one: the
 * stored account then has `passwordRef` and an empty `password`
 * (`stores/emailSecrets.ts`). Without a keychain it is kept inline here,
 * as the Brave and inference API keys are.
 *
 * `sendEnabled` is the per-account Allow sending switch: it offers
 * `email_compose`, whose drafts the user reviews and sends.
 */
export type { EmailAccount };

export interface EmailIntegrationConfig {
	accounts: EmailAccount[];
}

export interface McpIntegrationConfig {
	servers: McpServerConfig[];
}

export interface DavIntegrationConfig {
	accounts: DavAccount[];
}

export interface IntegrationsConfig {
	email: EmailIntegrationConfig;
	mcp: McpIntegrationConfig;
	dav: DavIntegrationConfig;
}

/**
 * The network proxy, for every outbound request except web search (model and
 * runtime downloads, MCP servers, CalDAV/CardDAV, ComfyUI installs, the
 * Python sandbox). Web search has its own, `SearchProxyConfig`.
 * `mode: 'none'` bypasses the proxy entirely; `mode: 'manual'` routes every
 * egress request through `url` unless the target matches an entry in
 * `bypass`. The bypass list is free-form text — one entry per line or
 * comma-separated — where each entry is one of:
 *   - a hostname (e.g. `example.com`) which matches the host and any subdomain
 *   - an IP literal (e.g. `192.168.1.5`) — exact match
 *   - a CIDR block (e.g. `10.0.0.0/8`, `2001:db8::/32`) — subnet match
 *
 * Stored alongside other settings in localStorage; the Rust backend
 * re-parses `bypass` per request (no hot path).
 */
export type ProxyMode = ProxyConfig['mode'];

export type { ProxyConfig };
export type { SandboxNetAccess };

/**
 * The web search proxy: web_search, fetch_url and image search, which talk to
 * search engines and the pages they return. Kept apart from the network proxy
 * because the two do different jobs: a search proxy keeps engines from rate
 * limiting or profiling one address, a network proxy is how traffic leaves a
 * network at all. `'network'` follows the network proxy.
 */
export interface SearchProxyConfig {
	mode: 'none' | 'network' | 'manual';
	url: string;
	bypass: string;
	/** Where the password is kept, with `url` holding the rest (see
	 *  `stores/proxySecrets`). */
	passwordRef?: string;
}

/**
 * Agent Skills (`SKILL.md` folders; see `src-tauri/src/skills/` and
 * `plan/archive/skills/`). Which skills exist is read from disk; this only holds the
 * user's choices about them.
 */
export interface SkillsConfig {
	/** Extra folders to read skills from, such as `~/.claude/skills`. */
	extraDirs: string[];
	/** Names of skills the user switched off. */
	disabled: string[];
	/**
	 * Whether the model sees the skill list and may load a skill by itself.
	 * `auto`: on for a remote or OpenRouter backend, off for the local model,
	 * which follows "notice, load, then follow" poorly. `/name` works in every
	 * case.
	 */
	autonomous: 'auto' | 'on' | 'off';
	/**
	 * The user's answer for each repo root whose `AGENTS.md` and project
	 * skills could reach a turn, keyed by absolute path. Absent means they
	 * haven't been asked yet; a cloned repo's instructions are a stranger's
	 * until they say yes.
	 */
	trustedRepos: Record<string, RepoTrust>;
}

/**
 * One answer about a repo, and what the repo was when it was given: a
 * different `origin` means a different repo now sits at that path, and a
 * skill that wasn't there was never agreed to. See `skills/project.ts`.
 */
export interface RepoTrust {
	trusted: boolean;
	/** The `origin` URL; null for a repo without one. Absent on answers given
	 *  before it was recorded, and filled in on the next turn there. */
	origin?: string | null;
	/** The project skills' names; absent likewise. */
	skills?: string[];
}

/** Answers were plain booleans before the repo's identity was recorded. */
/** A stored map of switches, keeping only its true/false values; anything else is `{}`. */
function booleanRecord(value: unknown): Record<string, boolean> {
	if (!value || typeof value !== 'object' || Array.isArray(value)) return {};
	return Object.fromEntries(
		Object.entries(value).filter((e): e is [string, boolean] => typeof e[1] === 'boolean')
	);
}

/** A stored map of plain-JSON values, dropping any entry that isn't; anything else is `{}`. */
export function jsonRecord(value: unknown): Record<string, unknown> {
	if (!value || typeof value !== 'object' || Array.isArray(value)) return {};
	const out: Record<string, unknown> = {};
	for (const [k, v] of Object.entries(value)) {
		try {
			const plain = JSON.stringify(v);
			if (plain !== undefined) out[k] = JSON.parse(plain);
		} catch {
			// A cycle, a BigInt: not JSON, so the helper falls back to its defaults.
		}
	}
	return out;
}

function migrateTrustedRepos(repos: Record<string, unknown>): Record<string, RepoTrust> {
	return Object.fromEntries(
		Object.entries(repos).map(([root, v]) => [
			root,
			typeof v === 'boolean' ? { trusted: v } : (v as RepoTrust)
		])
	);
}

export const defaultSkills: SkillsConfig = {
	extraDirs: [],
	disabled: [],
	autonomous: 'auto',
	trustedRepos: {}
};

/** A backend a generation server runs, for the saved list. */
export type GenerationServerKind =
	'comfyui' | 'lemonade' | 'llama-toolchest' | 'ace-server' | 'llama-server';

/**
 * A saved generation server. `keyId` is a named key from Settings → API keys;
 * ComfyUI and Lemonade keep their own secret, so theirs is null.
 */
export interface GenerationServer {
	kind: GenerationServerKind;
	url: string;
	keyId: string | null;
}

/**
 * The saved list for an install from before it existed: every address the
 * generation settings hold, so the dropdowns are not empty after the update.
 */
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

/** An address as the saved list compares it: trimmed, without a trailing slash. */
const TOOL_CHOICES: readonly ToolChoice[] = ['auto', 'bundled', 'system', 'custom'];

/**
 * The stored ffmpeg choice. Settings from before there was one keep the paths
 * they set: those were tried first then, which is what Custom does now.
 */
function storedFfmpegChoice(rest: Record<string, unknown>): ToolChoice {
	if (TOOL_CHOICES.includes(rest.videoFfmpegChoice as ToolChoice)) {
		return rest.videoFfmpegChoice as ToolChoice;
	}
	const set = (v: unknown) => typeof v === 'string' && v.trim() !== '';
	return set(rest.videoFfmpegPath) || set(rest.videoFfprobePath) ? 'custom' : 'auto';
}

/**
 * The stored melt choice. A melt path set before there was one was tried
 * first then, which is what Custom does now.
 */
function storedMeltChoice(rest: Record<string, unknown>): ToolChoice {
	if (TOOL_CHOICES.includes(rest.videoMeltChoice as ToolChoice)) {
		return rest.videoMeltChoice as ToolChoice;
	}
	return typeof rest.videoMeltPath === 'string' && rest.videoMeltPath.trim() !== ''
		? 'custom'
		: 'auto';
}

export function normalizeServerUrl(url: string): string {
	return url.trim().replace(/\/+$/, '');
}

export interface AppSettings {
	responseFormat: ResponseFormat;
	/**
	 * Ask the model to put relevant pictures in its answers. On by default.
	 *
	 * Purely a prompt nudge: the image tools are in the schema either way, so
	 * with this off "show me a picture of X" still works and the model may
	 * still offer one unprompted. All this changes is whether it volunteers.
	 */
	includeImages: boolean;
	theme: ThemeMode;
	accentColor: AccentColor;
	/** Browser-style UI zoom factor (1 = 100%). One of UI_SCALE_STEPS. */
	uiScale: number;
	ttsVoice: string;
	/**
	 * What `generate_speech` and a video sequence's narration speak with:
	 * the bundled Kokoro, or a llama.cpp `/tts` server (directly or through
	 * llama-toolchest) that can copy a saved voice. Reading answers aloud
	 * always uses Kokoro.
	 */
	speechBackendKind: 'kokoro' | 'llama-server';
	speechServerBaseUrl: string;
	speechServerApiKeyId: string | null;
	speechServerModelId: string;
	searchProvider: SearchProvider;
	/** Inline only where no secret store works; otherwise empty, with the key
	 *  kept under `brave:key` and `braveApiKeySaved` set. */
	braveApiKey: string;
	braveApiKeySaved: boolean;
	searxngUrl: string;
	/**
	 * Path to the Chrome/Chromium executable browser-assisted search should
	 * drive. Empty means "detect one" — this exists for installs in places the
	 * per-OS candidate list doesn't cover, which every such list eventually
	 * meets.
	 */
	browserPath: string;
	/**
	 * Serve a limited chat client to browsers on this machine's network. Off by
	 * default, and off is the only safe default: enabling it puts a port on the
	 * LAN and spends this machine's GPU on whoever holds the link. See
	 * `lib/remote/`.
	 */
	remoteAccessEnabled: boolean;
	remoteAccessPort: number;
	/**
	 * The shared secret embedded in the link the host hands out. Minted here
	 * (Web Crypto) rather than in Rust, so rotating it is a settings write.
	 */
	/** Inline only where no secret store works; otherwise empty, with the
	 *  token kept under `remote:token` and `remoteAccessTokenSaved` set. */
	remoteAccessToken: string;
	remoteAccessTokenSaved: boolean;
	/**
	 * Who may chat without the link: nobody (`tokens`), the computers in
	 * `remoteAccessTrustedHosts` (`trusted`), or anyone on a private network
	 * (`lan`). The link works in every mode. Kept apart from Remote control's
	 * `ownerApiAccess`: guests and the owner's own computers are different
	 * people.
	 */
	remoteAccessMode: 'tokens' | 'trusted' | 'lan';
	/** Hostnames or IP addresses, for `remoteAccessMode: 'trusted'`. */
	remoteAccessTrustedHosts: string[];
	/**
	 * The name guests reach this computer by when it isn't its own hostname
	 * (a VPN's DNS name, say). Links and QR codes use it, and the server
	 * accepts it as this computer's name; empty means the LAN address.
	 */
	remoteAccessLinkHost: string;
	/**
	 * Settings → Remote control: the owner API, for the owner's own devices
	 * (plan/archive/remote-api/). Off by default; on, it listens on this computer only
	 * unless `ownerApiBindAll`. Its devices and their tokens live in Rust
	 * (`owner-clients.json`), never here.
	 */
	ownerApiEnabled: boolean;
	ownerApiPort: number;
	ownerApiBindAll: boolean;
	/**
	 * Where other devices reach it, for pairing links and QR codes: e.g.
	 * `https://box.tailnet.ts.net` behind `tailscale serve`. Empty: the
	 * address it listens on.
	 */
	ownerApiLinkBase: string;
	/**
	 * Who may connect without a token: nobody (`tokens`), the computers in
	 * `ownerApiTrustedHosts` (`trusted`), or anyone on a private network
	 * (`lan`). Tokens work in every mode.
	 */
	ownerApiAccess: 'tokens' | 'trusted' | 'lan';
	/** Hostnames or IP addresses, for `ownerApiAccess: 'trusted'`. */
	ownerApiTrustedHosts: string[];
	/**
	 * A computer let in without a token may also read and change settings
	 * (`settings.get` / `settings.patch`). Off: it gets every other
	 * permission, but settings need a device whose token has them.
	 */
	ownerApiTrustedSettings: boolean;
	/**
	 * Settings → Remote control → Other computers (plan/archive/instance-sync/): show
	 * the owner's other computers' sessions and chats here, through their
	 * Remote control. Off by default.
	 */
	peersEnabled: boolean;
	/**
	 * The computers trusted, each pinned to its certificate's fingerprint. A
	 * token, when `auth` is `token`, is in the secret store under
	 * `peer:<instanceId>`, never here.
	 */
	peers: PeerConfig[];
	/** Instance ids the owner chose not to trust: never offered as found again. */
	refusedPeers: string[];
	contextSize: number;
	/**
	 * "Let models use system RAM". On: `start_server` omits `--n-gpu-layers`,
	 * so llama.cpp's fit keeps what it can in VRAM and moves the rest —
	 * MoE experts first, then whole layers — to system RAM, and the Context
	 * Size picker's ceiling counts spare RAM as well as VRAM. Off (default):
	 * every layer is pinned to VRAM and the picker disables sizes that don't
	 * fit there. The name predates the switch doing anything beyond unlocking
	 * picker sizes; kept to avoid a settings migration. See `InferenceSection`.
	 */
	allowSpillToSystemRam: boolean;
	/**
	 * Load the vision projector (mmproj) onto the CPU rather than the GPU
	 * (`--no-mmproj-offload`). The projector is 0.9-1.2 GB for the models we
	 * ship, and it sits in VRAM for the whole session even though it only does
	 * work on turns that contain an image — so moving it to system RAM hands
	 * that much back to the KV cache, typically a full rung of context.
	 *
	 * The cost lands entirely on image turns, where encoding runs on the CPU
	 * (seconds rather than well under one). Text-only turns are unaffected.
	 * Off by default; requires a server restart to take effect.
	 */
	visionProjectorInSystemRam: boolean;
	/**
	 * Concurrent streams on the local llama-server: 1, 2 or 4. Above 1 a
	 * background job or memory pass can run beside chat. Each stream gets the
	 * full `contextSize`, so the KV cache grows by this factor and the
	 * Context Size picker counts it. Restarts the server. See
	 * `ServerConfig::build_args`.
	 */
	localParallelSlots: number;
	/**
	 * KV cache quantization passed to llama-server (`--cache-type-k` /
	 * `--cache-type-v`). `q8_0` is the balanced default; `q4_0` roughly halves
	 * KV VRAM (unlocking larger contexts on dense 24B–32B models at a small
	 * precision trade-off); `f16` uses unquantized KV. Restarts the server.
	 */
	kvCacheQuant: KvCacheQuant;
	/**
	 * Raw arguments appended to the local llama-server's command line, after
	 * Haruspex's own so they override them. Split by `splitServerArgs`.
	 * Takes effect on the next restart.
	 */
	llamaServerExtraArgs: string;
	/**
	 * Max output tokens for a normal agent turn. Distinct from `contextSize`,
	 * which bounds the whole window — this bounds only what the model generates
	 * in one response.
	 */
	maxResponseTokens: number;
	/**
	 * Max output tokens for a turn whose job is to write a file. Needs far more
	 * headroom than a normal turn: an 18 KB markdown document is ~5k tokens
	 * before JSON escaping, and a reasoning model spends the same budget on its
	 * `<think>` block first. Too low and the write is cut off mid-content —
	 * which the parser now refuses outright rather than salvaging.
	 */
	maxResponseTokensFileWrite: number;
	ttsReadTablesByColumn: boolean;
	searchRecency: 'any' | 'day' | 'week' | 'month' | 'year';
	audioOutputDevice: string;
	audioInputDevice: string;
	/** The whisper model voice input uses: base.en (fast, English) or
	 *  large-v3-turbo (multilingual, the file the video tools download). */
	speechModel: 'base.en' | 'large-v3-turbo';
	dismissedStartupNotice: boolean;
	keepRecentToolResults: boolean;
	/**
	 * Filename (basename, e.g. "Qwen3.5-9B-Q4_K_M.gguf") of the model the
	 * user most recently activated in Settings → Models. Persisted so the
	 * choice survives app restarts and re-entering the Settings page;
	 * `''` means "no preference recorded yet" — callers fall back to
	 * whatever `find_any_model` returns from disk.
	 */
	activeLocalModelFilename: string;
	/**
	 * Set once the user has seen (and dismissed) the notice that the
	 * recommended model lineup changed and their current model is now a
	 * legacy one. Keeps the Settings → Models banner from reappearing on
	 * every visit after they've acknowledged it.
	 */
	legacyModelNoticeDismissed: boolean;
	/**
	 * Chat and research only, for small models and slow machines: Chat offers
	 * a small fixed tool set (`_leanProfile.ts`) and its prompt names nothing
	 * else. Settings → General → Lean mode.
	 */
	leanMode: boolean;
	/**
	 * Show the Home tab. Off hides it and pauses its cards: fetched cards stop
	 * reading and their jobs skip scheduled runs. Settings → General → Home tab.
	 */
	homeTab: boolean;
	/**
	 * Show the Notebooks tab. Off also hides the notebook tools from agents
	 * and the "Save to notebook" buttons; notebooks are kept.
	 * Settings → General → Notebooks tab.
	 */
	notebooksTab: boolean;
	/** Notebooks settings: Settings → Notebooks. */
	notebooks: NotebookSettings;
	/**
	 * Which job runs hold the computer awake (`agent/jobs/keepAwake.ts`).
	 * `except-home` leaves out Home card jobs (job types marked `background`).
	 * Settings → General → Keep the computer awake.
	 */
	jobKeepAwake: JobKeepAwake;
	/**
	 * Lean mode also offers Chat `fs_write_text` and `fs_write_document`
	 * (`LEAN_WRITE_TOOLS`), so research can end in a file. Read only while
	 * `leanMode` is on. Settings → General → Lean mode → Lean + files.
	 */
	leanFileWrites: boolean;
	/**
	 * Interactive Chat and the Code tab send the core tools in full and list
	 * the rest by family; the model loads a family with `load_tools`
	 * (`agent/tools/deferred.ts`). `auto` follows the model's size.
	 * Settings → General → Load tools when needed.
	 */
	deferTools: DeferTools;
	/**
	 * The one-time offer of lean mode has been made: by the setup wizard's
	 * Lean or Full step, or to an existing user by the notice.
	 */
	leanNoticeShown: boolean;
	/**
	 * Models the header badge has already suggested the full app for, or that
	 * were in use when lean mode was switched: each gets the hint once at most.
	 */
	leanHintedModels: string[];
	/**
	 * Master switch for screen capture. Off by default: an assistant that can
	 * see the screen is a different thing from one that cannot, and that has
	 * to be a decision the user made rather than one they inherited.
	 */
	screenCaptureEnabled: boolean;
	/**
	 * Ask before each screenshot the assistant takes. On by default: no desktop
	 * dialog shows for it, so this prompt is the only moment the user sees one
	 * coming. Turn it off to let it capture when asked without confirming.
	 */
	screenCaptureConfirm: boolean;
	/**
	 * Offer the model `haruspex_feedback`, and ask it after each job run, so it
	 * can report where Haruspex's own tools got in its way. Off by default: it
	 * is for whoever is improving Haruspex, and the reports are kept on disk.
	 */
	agentFeedbackEnabled: boolean;
	/**
	 * Master switch for the Python code sandbox. On by default. When false,
	 * run_python / install_package / reset_python are filtered out of the
	 * model's tool list entirely, the same way fs tools are when no working
	 * directory is set.
	 */
	sandboxEnabled: boolean;
	/**
	 * Controls when the user is prompted before the Python sandbox runs
	 * model-authored code. 'off' runs every code call without asking
	 * (only meaningful for users who fully trust the model on this
	 * machine); 'once-per-chat' prompts on the first run_python in a
	 * chat and remembers the answer for that chat; 'every-run' prompts
	 * every single time.
	 */
	sandboxApproval: 'off' | 'once-per-chat' | 'every-run';
	/**
	 * Wall-clock timeout for a single sandbox tool call (run_python /
	 * install_package). Capped 5-300 seconds in the UI; the manager
	 * enforces interrupt-then-terminate escalation when crossOriginIsolated
	 * is true (otherwise just terminate).
	 */
	sandboxTimeoutSeconds: number;
	/**
	 * What model-written Python may reach: public addresses only, those and
	 * the local network, or this machine's own services as well.
	 */
	sandboxNetAccess: SandboxNetAccess;
	/**
	 * Whether to enable Qwen 3's reasoning/thinking mode. When on, the
	 * model emits a <think> block before its answer, which helps with
	 * code-heavy tasks (planning Python sandbox calls, debugging
	 * tracebacks) at the cost of more tokens per turn. Defaults to on
	 * because the reasoning quality improvement is large for the kinds
	 * of tasks Haruspex is used for; users can flip it off in Settings
	 * to save context on lighter chat workloads.
	 */
	thinkingEnabled: boolean;
	/**
	 * Let llama-server drive the model's bundled multi-token-prediction head as
	 * a self-speculative draft (`--spec-type draft-mtp`). Faster decoding on
	 * the models that carry one; no effect on the ones that don't, since the
	 * flag is gated on the registry's per-model capability.
	 *
	 * On by default, but switchable: llama.cpp's Vulkan MTP path is new, and a
	 * bad interaction there reads as model corruption rather than as a decode
	 * setting. Requires a server restart to take effect.
	 */
	mtpEnabled: boolean;
	/**
	 * How hard the model should think, for models that expose effort as a
	 * separate axis from on/off (Qwen 3.8: `low` / `medium` / `xhigh`).
	 *
	 * `null` means "let the model decide" — no effort is sent and the
	 * template's own default applies. That used to be the shipped default, on
	 * the reasoning that an upgrade shouldn't change every job's behavior. It
	 * backfired: Qwen 3.8's own default is `xhigh`, so the models we recommend
	 * from 16 GB up were thinking at maximum effort out of the box and
	 * spending the context window on it before a coding turn could finish. We
	 * now ship `medium` and migrate installs that never chose a level (see
	 * `reasoningEffortDefaulted`); `null` remains selectable as "Model
	 * default" and is honoured once chosen.
	 *
	 * The value is validated against the active model's advertised levels at
	 * request time (`resolveEffort`), so a level left over from a different
	 * model is dropped rather than sent. Vocabularies are per-model and a
	 * wrong value is a 500, not a fallback.
	 */
	reasoningEffort: string | null;
	/**
	 * True once the `medium` effort default has been applied to this install.
	 * Lets the migration tell "never chose a level" (adopt the new default)
	 * apart from "deliberately chose Model default" (leave `null` alone) —
	 * `??` cannot, since both read as `null`.
	 *
	 * Remove a release after the migration ships.
	 */
	reasoningEffortDefaulted: boolean;
	/**
	 * True once the raised file-write output cap has been applied to this
	 * install. Lets the migration tell "never changed it" (adopt the new
	 * default) apart from "deliberately chose 32768" (leave it alone) — the
	 * stored number alone cannot, since both read as 32768.
	 *
	 * Remove a release after the migration ships.
	 */
	maxResponseTokensFileWriteDefaulted: boolean;
	/**
	 * Chat tab: extra instructions appended to the built-in system prompt.
	 * Empty string means "no addition". Free-form text edited in Settings →
	 * Chat; we append it verbatim under a CUSTOM INSTRUCTIONS heading so it
	 * sits after the built-in rules but before the response-format directive.
	 */
	customSystemPrompt: string;
	/**
	 * Code tab: the same, for the coding agent (Settings → Code). Split from
	 * `customSystemPrompt`, which used to cover both; `load()` copies that
	 * value here once.
	 */
	codeCustomSystemPrompt: string;
	inferenceBackend: InferenceBackendConfig;
	/** Named API keys shared across inference backends + per-job overrides. */
	apiKeys: StoredApiKey[];
	integrations: IntegrationsConfig;
	proxy: ProxyConfig;
	searchProxy: SearchProxyConfig;
	/**
	 * Optional path to the shell binary the Shell tab launches. Empty
	 * string means "auto-detect from $SHELL with /bin/bash fallback"
	 * (the Rust side's default). Lets power users pin nu, fish, or a
	 * non-default install path.
	 */
	shellBinary: string;
	/**
	 * The shell picked from the toolbar on Windows (a PowerShell variant or a
	 * WSL distro). When set it takes priority over shellBinary; null means use
	 * the platform default / shellBinary. Only meaningful on Windows.
	 */
	shellSelection: ShellSelection | null;
	/**
	 * How many of the most-recent completed shell commands (and their
	 * output) to attach automatically to every chat message sent from
	 * the Shell-tab sidebar. 0 disables auto-attach. Default 3.
	 */
	shellHistoryTurnsForPrompt: number;
	/**
	 * Include the tail of the user's shell *history file*
	 * (`$HISTFILE` / `~/.bash_history` / `~/.zsh_history` / fish) as
	 * breadcrumbs in the Shell assistant's system prompt. That file spans
	 * other terminals and previous sessions — not just the current one —
	 * so it can surface unrelated activity to the model. On by default
	 * (the continuity is usually helpful); the lines sent are disclosed
	 * above each message in the sidebar, and this switch turns them off
	 * entirely for privacy.
	 */
	shellIncludeHistoryFile: boolean;
	/**
	 * Maximum size in bytes for the *output* of any single captured
	 * shell command attached to a chat message. When a command's output
	 * exceeds this, the middle is dropped — the head + tail of the
	 * output stay, with a "[middle truncated — N bytes total]" marker.
	 * Prevents one big dmesg / journalctl / log dump from blowing the
	 * model's context. 0 disables truncation. Default 8192 (8 KiB).
	 */
	shellMaxBytesPerCapture: number;
	/**
	 * Width in pixels of the Shell-tab assistant sidebar. Persisted so
	 * dragging the resize handle survives restarts. Clamped 320..most
	 * of the viewport at apply time.
	 */
	shellSidebarWidth: number;
	/**
	 * Whether newly opened Shell sessions start with Full access (the
	 * assistant runs commands in the terminal and edits files). Off by
	 * default — new shells open Read-only, and the user flips the lock
	 * per session in the sidebar header. Only affects shells opened after
	 * the change. Was `shellCodeModeDefault`; `load()` carries it over.
	 */
	shellFullAccessDefault: boolean;
	/**
	 * Cross-chat memory: extract stable facts from conversations and recall
	 * them in later ones. On by default for new installs: the setup wizard
	 * fetches the embedding model it needs (`fetchModelForDefault`). See
	 * `stores/memory.svelte.ts` and `plan/archive/agentic-memory/`.
	 *
	 * True here is necessary but not sufficient: the embedding model must
	 * also be present. Settings restored onto a fresh machine can carry
	 * `true` with no model on disk, and nothing may auto-download to fix it.
	 */
	memoryEnabled: boolean;
	/**
	 * Ask before `remember_this` writes a fact. On by default: a chat turn can
	 * read a web page or a file, and a tool result is untrusted text — the
	 * prompt is what stops a "remember X" planted in a document from landing
	 * silently. Turn it off to save without confirming.
	 */
	memoryConfirmWrites: boolean;
	skills: SkillsConfig;
	/**
	 * Code tab: when true, `run_command` runs risk-flagged commands without
	 * prompting. Off by default — the user opts into a "trust the model on
	 * this machine" posture explicitly.
	 */
	codeAutoApprove: boolean;
	/**
	 * Code: Auto-fix turns for one problem on a session's PR (a failing
	 * check, a conflict) before Auto-fix gives up. 1–10 (#1391).
	 */
	codePrFixTries: number;
	/**
	 * Code mode: default wall-clock timeout (seconds) for a single
	 * `run_command` call. The model can override per call; this is the
	 * fallback. Clamped 5–1800 in the UI.
	 */
	codeRunCommandTimeoutSecs: number;
	/**
	 * How the Code-mode `run_command` tool executes when driven from a Shell
	 * session: `'auto'` drives the interactive PTY when shell integration is
	 * available and falls back to a one-shot capture otherwise; `'pty'` forces
	 * the terminal path; `'oneshot'` forces a fresh `bash -c` capture.
	 */
	codeCommandExec: 'auto' | 'pty' | 'oneshot';
	/**
	 * The most memory one agent command may use, as a percentage of RAM; 0 is
	 * no limit. Applies to one-shot commands (jobs, and Code mode when it isn't
	 * driving the terminal) on Linux with a systemd user session — see
	 * `src-tauri/src/command_scope.rs`.
	 */
	commandMemoryLimitPercent: number;
	/**
	 * Which server makes music, if any. `'none'` is the shipped default, and
	 * the `generate_music` tool is offered only off it.
	 */
	musicBackendKind: MusicBackendKind;
	/** A llama-toolchest's music instances: address, named key, instance id. */
	musicToolchestBaseUrl: string;
	musicToolchestApiKeyId: string | null;
	musicToolchestModelId: string;
	/**
	 * acestep.cpp's ace-server, reached directly: its address, and the DiT
	 * model a song names (empty for the server's own).
	 */
	musicAceBaseUrl: string;
	musicAceModel: string;
	/** A song's length when the request names none, in seconds (5–240). */
	musicDefaultDurationSec: number;
	/**
	 * Which server makes video clips, if any: only a llama-toolchest's video
	 * instances. `'none'` is the shipped default, and `generate_video` is
	 * offered only off it.
	 */
	/**
	 * Generation servers saved in Settings → Image generation, Music and Video, to switch
	 * between without typing the address again. A llama-toolchest is listed in
	 * all three; the others only where their backend is.
	 */
	generationServers: GenerationServer[];
	/**
	 * The image models the image tools use, in the order they are tried (see
	 * `#lib/image/entries.ts`), edited in Settings → Image generation. An install from
	 * before the list is seeded once from its old single-backend fields
	 * (`#lib/image/fields.ts`).
	 */
	imageModels: ImageModelEntry[];
	/**
	 * The video models `generate_video` and video-sequence jobs use, in the
	 * order they are tried (see `#lib/videogen/entries.ts`), edited in
	 * Settings → Video generation. An install from before the list is seeded
	 * once from its old single-instance fields (`#lib/videogen/fields.ts`).
	 */
	videoModels: VideoModelEntry[];
	/**
	 * The upscalers `upscale_image` tries before an image model's own, in
	 * order (see `#lib/upscale/entries.ts`), edited in Settings → Image generation →
	 * Upscalers. Only llama-toolchest instances so far.
	 */
	imageUpscalers: UpscalerEntry[];
	/** The video upscalers `upscale_video` picks among, in order; Settings → Video generation → Upscalers. */
	videoUpscalers: UpscalerEntry[];
	/**
	 * Whether each list has been filled once from the upscalers its models'
	 * servers have (`#lib/upscale/seed.ts`), so a removed one stays removed.
	 */
	upscalersSeeded: { image: boolean; video: boolean };
	/**
	 * Which helpers are on (Settings → Code → Helpers), by helper id; absent
	 * or false is off. See `#lib/helpers/registry.ts`.
	 */
	codeHelpers: Record<string, boolean>;
	/**
	 * Each helper's own settings, by helper id: plain JSON that the helper
	 * parses (`helperConfig` in `#lib/helpers/registry.ts`). Absent means
	 * the helper's defaults.
	 */
	codeHelperConfig: Record<string, unknown>;
	/** Settings → Video editing's switch: the video tools are offered only while it is on. */
	videoEditingEnabled: boolean;
	/**
	 * Which ffmpeg and ffprobe Settings → Video editing uses: automatic (the
	 * bundled pair, then the system's, then an editor's), only the bundled
	 * pair, only the system's, or the two paths below.
	 */
	videoFfmpegChoice: ToolChoice;
	/** The same choice for melt. */
	videoMeltChoice: ToolChoice;
	/**
	 * Paths to ffmpeg, ffprobe and melt set in Settings → Video editing. They
	 * count only with their choice custom.
	 */
	videoFfmpegPath: string;
	videoFfprobePath: string;
	videoMeltPath: string;
	/** The format a new video project is made in. */
	videoPreset: VideoPreset;
	/** Settings → Video editing → Editor: which editor's project a new video is. */
	videoEditor: Format;
	/**
	 * An intro and outro to put on every video, anywhere on disk. The only
	 * files outside the working folder the video tools may read.
	 */
	videoIntroPath: string;
	videoOutroPath: string;
	/** The H.264 encoder renders use: `libx264`, or a hardware one that passed its test. */
	videoEncoder: string;
	/**
	 * The cameras in Settings → Cameras. A network camera's password is in the
	 * secret store (`cameraSecrets.ts`); the config holds only its key.
	 */
	cameras: CameraConfig[];
	/**
	 * Remote inference servers (base URLs) the user has marked as their own,
	 * so camera frames and sound may go to them. Every other remote model is
	 * refused the camera tools.
	 */
	cameraTrustedServers: string[];
	/** Days the ambient log keeps an entry. */
	cameraEventRetentionDays: number;
	/** Where camera alert emails go (Settings → Cameras → Alerts). */
	cameraAlerts: CameraAlertsSettings;
	/**
	 * Max agent-loop iterations (model calls) for a Code-mode turn when
	 * `codeMaxIterationsEnabled` is true. Remembered even when toggled off.
	 */
	codeMaxIterations: number;
	/** Whether the Code tab enforces `codeMaxIterations` (false = unlimited). */
	codeMaxIterationsEnabled: boolean;
	/**
	 * Max agent-loop iterations (model calls) for a chat-tab turn when
	 * `chatMaxIterationsEnabled` is true. Deep research uses at least 25 when
	 * enabled; unlimited when disabled.
	 */
	chatMaxIterations: number;
	/** Whether the Chat tab enforces `chatMaxIterations` (false = unlimited). */
	chatMaxIterationsEnabled: boolean;
	/** Chat tab: the folder a new chat starts in; '' for none. */
	chatDefaultWorkingDir: string;
	/**
	 * Max agent-loop iterations for a Shell assistant turn when
	 * `shellMaxIterationsEnabled` is true. Remembered even when toggled off.
	 */
	shellMaxIterations: number;
	/** Whether the Shell tab enforces `shellMaxIterations` (false = unlimited). */
	shellMaxIterationsEnabled: boolean;
	/** One-time load migration flag for toggleable step limits. */
	stepLimitsMigrated?: boolean;
	/**
	 * Code tab: the most a background process's log keeps, in MiB; past it
	 * the oldest output is dropped. Clamped 1–1024 here and in Rust.
	 */
	codeBgLogCapMb: number;
	/**
	 * Code tab: what the agent may hand to a subtask (`delegate`'s child
	 * agent). 'off' withdraws the tool; 'read' offers read-only subtasks.
	 */
	codeSubtasks: 'off' | 'read' | 'write';
	/**
	 * Code tab: the most model rounds a subtask (`delegate`'s child) takes
	 * before it has to report, 5–200. Its one nudge pass gets its own 15 on
	 * top. Profiled children (`delegate_3d`) keep their own limit.
	 */
	codeSubtaskMaxRounds: number;
	/**
	 * Windows: run the agent's commands in a Windows folder with the
	 * Microsoft Store's PowerShell 7 when it is the only PowerShell 7,
	 * rather than Windows PowerShell 5.1. Windows starts it outside the
	 * command's Job object, so Stop may miss what a command started and
	 * there is no memory limit (`shell::catalog::agent_powershell`).
	 */
	codeStorePowershell: boolean;
	/** Home tab: the default Jobs and Code sessions cards were added once. */
	homeSeeded: boolean;
	/** Code tab: the folder the last new session used, offered for the next. */
	codeLastRoot: string;
	/** Code tab on Windows: the WSL distro `codeLastRoot` is in; '' for none. */
	codeLastWslDistro: string;
	/** Code tab: whether the last new session asked for its own worktree. */
	codeNewWorktree: boolean;
	/** Code tab: the session sidebar's width in px. */
	codeSidebarWidth: number;
	/** The Chat tab's conversation list, in px; dragged at its right edge. */
	chatSidebarWidth: number;
	/** Code tab: whether the session sidebar is shown. */
	codeSidebarOpen: boolean;
	/** Jobs tab: the job list's width in px. */
	jobsSidebarWidth: number;
	/**
	 * Jobs tab: start a run only when no other run is going, even when the
	 * model has free slots. For benchmarks, so a run has the model to itself.
	 */
	jobsOneAtATime: boolean;
}

/** Exported for the chat store's one-time legacy working-dir migration. */
/** Default per-surface access for migrated and newly added MCP servers. */
export const DEFAULT_MCP_ACCESS: Readonly<McpServerAccess> = Object.freeze({
	chat: true,
	code: true,
	shell: false
});

export const SETTINGS_KEY = 'haruspex-settings';

const defaultInferenceBackend: InferenceBackendConfig = {
	mode: 'local',
	remoteBaseUrl: '',
	remoteServers: [],
	remoteApiKey: '',
	remoteModelId: '',
	remoteBackendKind: null,
	remoteEngine: null,
	remoteSampling: null,
	remoteReasoning: null,
	remoteParallel: null,
	allowParallelInference: false,
	openrouterKeyStatus: null,
	openrouterKeyStatusAt: null,
	openrouterReasoningEffort: null,
	remoteProfiles: {}
};

const defaultIntegrations: IntegrationsConfig = {
	email: { accounts: [] },
	mcp: { servers: [] },
	dav: { accounts: [] }
};

const defaultProxy: ProxyConfig = {
	mode: 'none',
	url: '',
	bypass: ''
};

const defaultSearchProxy: SearchProxyConfig = {
	mode: 'network',
	url: '',
	bypass: ''
};

// Canonical user-facing defaults. These are the single source of truth for
// values that also have to satisfy a Tauri command on the Rust side: the TS
// caller always resolves to these before invoking, so the Rust command no
// longer carries its own divergent fallback literal (audit X4/X5).
export const DEFAULT_CONTEXT_SIZE = 32768;
/**
 * Smallest local context offered. Below it the system prompt, the tools and
 * the reply reserve leave no room for a message. Matches `MIN_CONTEXT` in
 * `models.rs`.
 */
export const MIN_CONTEXT_SIZE = 32768;
/** Output cap for a normal agent turn. Historically the only cap, hardcoded. */
export const DEFAULT_MAX_RESPONSE_TOKENS = 8192;
/**
 * Output cap for file-writing turns — see `maxResponseTokensFileWrite`.
 *
 * Raised from 32768 after a guided-planning run failed three times writing a
 * ~31,000-character phase file: the model spent its budget reasoning, hit the
 * ceiling mid-`content`, and the call arrived with a path and nothing to
 * write. A real project's files are large, and a user has no way to connect
 * "requires non-empty content" to a number in Settings → Inference.
 *
 * Safe to raise on any backend: `clampToContext` caps the effective value at
 * half the context window, so a small model gets a proportionate ceiling
 * rather than one that starves its own prompt budget.
 */
export const DEFAULT_MAX_RESPONSE_TOKENS_FILE_WRITE = 65536;

/** What the file-write cap defaulted to before that. See the load() migration. */
const LEGACY_MAX_RESPONSE_TOKENS_FILE_WRITE = 32768;
/** Bounds for both caps, so a typo can't wedge every turn. */
export const MIN_MAX_RESPONSE_TOKENS = 512;
export const MAX_MAX_RESPONSE_TOKENS = 131072;

/**
 * Clamp a response-token cap into the supported range. Coerces rather than
 * rejects: the clamped value is what gets shown and persisted, so the setting
 * always matches the number the agent loop actually uses.
 */
export function clampResponseTokens(n: number): number {
	if (!Number.isFinite(n)) return DEFAULT_MAX_RESPONSE_TOKENS;
	return Math.min(MAX_MAX_RESPONSE_TOKENS, Math.max(MIN_MAX_RESPONSE_TOKENS, Math.trunc(n)));
}
export const MIN_MAX_ITERATIONS = 5;
export const MAX_MAX_ITERATIONS = 500;
export const MIN_CHAT_MAX_ITERATIONS = MIN_MAX_ITERATIONS;
export const MAX_CHAT_MAX_ITERATIONS = MAX_MAX_ITERATIONS;
/** Deep research's floor when Chat's step limit is enabled. */
export const DEEP_RESEARCH_MIN_ITERATIONS = 25;

const LEGACY_CODE_MAX_ITERATIONS = 40;
const LEGACY_SHELL_MAX_ITERATIONS = 40;
const LEGACY_CHAT_MAX_ITERATIONS = 10;

/** Clamp a configured step limit into [MIN_MAX_ITERATIONS, MAX_MAX_ITERATIONS]. */
export function clampStepLimit(setting: number | undefined, fallback: number): number {
	return typeof setting === 'number' && Number.isFinite(setting)
		? clampInt(setting, MIN_MAX_ITERATIONS, MAX_MAX_ITERATIONS)
		: fallback;
}

/** Steps a Code-tab turn may take (`null` = unlimited). */
export function codeTurnMaxIterations(
	s: Pick<AppSettings, 'codeMaxIterations' | 'codeMaxIterationsEnabled'> = getSettings()
): number | null {
	if (!s.codeMaxIterationsEnabled) return null;
	return clampStepLimit(s.codeMaxIterations, defaults.codeMaxIterations);
}

/** Steps a Shell-tab turn may take (`null` = unlimited). */
export function shellTurnMaxIterations(
	s: Pick<AppSettings, 'shellMaxIterations' | 'shellMaxIterationsEnabled'> = getSettings()
): number | null {
	if (!s.shellMaxIterationsEnabled) return null;
	return clampStepLimit(s.shellMaxIterations, defaults.shellMaxIterations);
}

/**
 * Steps a chat-tab turn may take (`null` = unlimited). When disabled, returns
 * `null` even for Deep Research; when enabled, enforces at least
 * {@link DEEP_RESEARCH_MIN_ITERATIONS} for Deep Research.
 */
export function chatTurnMaxIterations(
	setting: number,
	deepResearch: boolean,
	enabled = true
): number | null {
	if (!enabled) return null;
	const steps = clampStepLimit(setting, defaults.chatMaxIterations);
	return deepResearch ? Math.max(DEEP_RESEARCH_MIN_ITERATIONS, steps) : steps;
}

/** Steps a notebook chat turn may take (`null` = unlimited). */
export function notebookChatMaxIterations(
	setting: number | undefined,
	enabled = true
): number | null {
	if (!enabled) return null;
	return clampStepLimit(setting, defaults.notebooks.chatMaxIterations);
}
export const DEFAULT_SEARXNG_URL = 'http://localhost:8080';
export const DEFAULT_TTS_VOICE = 'af_heart';

const defaults: AppSettings = {
	responseFormat: 'standard',
	includeImages: true,
	theme: 'system',
	accentColor: 'teal',
	uiScale: 1,
	ttsVoice: DEFAULT_TTS_VOICE,
	speechBackendKind: 'kokoro',
	speechServerBaseUrl: '',
	speechServerApiKeyId: null,
	speechServerModelId: '',
	searchProvider: 'auto',
	browserPath: '',
	remoteAccessEnabled: false,
	// Unprivileged, memorable, and not something else's default.
	remoteAccessPort: 8787,
	remoteAccessToken: '',
	remoteAccessTokenSaved: false,
	remoteAccessMode: 'tokens',
	remoteAccessTrustedHosts: [],
	remoteAccessLinkHost: '',
	ownerApiEnabled: false,
	// Next to remote chat's 8787.
	ownerApiPort: 8788,
	ownerApiBindAll: false,
	ownerApiLinkBase: '',
	ownerApiAccess: 'tokens',
	ownerApiTrustedHosts: [],
	ownerApiTrustedSettings: false,
	peersEnabled: false,
	peers: [],
	refusedPeers: [],
	braveApiKey: '',
	braveApiKeySaved: false,
	searxngUrl: DEFAULT_SEARXNG_URL,
	contextSize: DEFAULT_CONTEXT_SIZE,
	allowSpillToSystemRam: false,
	visionProjectorInSystemRam: false,
	localParallelSlots: 1,
	kvCacheQuant: 'q8_0',
	llamaServerExtraArgs: '',
	maxResponseTokens: DEFAULT_MAX_RESPONSE_TOKENS,
	maxResponseTokensFileWrite: DEFAULT_MAX_RESPONSE_TOKENS_FILE_WRITE,
	ttsReadTablesByColumn: true,
	searchRecency: 'any' as const,
	audioOutputDevice: '',
	audioInputDevice: '',
	speechModel: 'base.en' as const,
	dismissedStartupNotice: false,
	keepRecentToolResults: true,
	activeLocalModelFilename: '',
	legacyModelNoticeDismissed: false,
	leanMode: false,
	homeTab: true,
	notebooksTab: true,
	notebooks: { semanticSearch: false, chatMaxIterations: 25, chatMaxIterationsEnabled: true },
	jobKeepAwake: 'except-home',
	leanFileWrites: false,
	deferTools: 'auto',
	leanNoticeShown: false,
	leanHintedModels: [],
	screenCaptureEnabled: false,
	screenCaptureConfirm: true,
	agentFeedbackEnabled: false,
	sandboxEnabled: true,
	sandboxApproval: 'once-per-chat',
	sandboxTimeoutSeconds: 60,
	sandboxNetAccess: 'lan',
	thinkingEnabled: true,
	mtpEnabled: true,
	// Not `null` ("model default"): Qwen 3.8 defaults itself to `xhigh`, which
	// burns the context window on thinking. Unknown levels are dropped at
	// request time, so this is inert on models with no effort axis.
	reasoningEffort: 'medium',
	reasoningEffortDefaulted: true,
	maxResponseTokensFileWriteDefaulted: true,
	customSystemPrompt: '',
	codeCustomSystemPrompt: '',
	inferenceBackend: defaultInferenceBackend,
	apiKeys: [],
	integrations: defaultIntegrations,
	proxy: defaultProxy,
	searchProxy: defaultSearchProxy,
	shellBinary: '',
	shellSelection: null,
	shellHistoryTurnsForPrompt: 3,
	shellIncludeHistoryFile: true,
	shellMaxBytesPerCapture: 8192,
	shellSidebarWidth: 480,
	shellFullAccessDefault: false,
	codeAutoApprove: false,
	codePrFixTries: 3,
	codeRunCommandTimeoutSecs: 30,
	codeCommandExec: 'auto',
	commandMemoryLimitPercent: 50,
	codeMaxIterations: 40,
	codeMaxIterationsEnabled: false,
	chatMaxIterations: 15,
	chatMaxIterationsEnabled: true,
	chatDefaultWorkingDir: '',
	shellMaxIterations: 40,
	shellMaxIterationsEnabled: false,
	stepLimitsMigrated: true,
	codeBgLogCapMb: 5,
	codeSubtasks: 'read',
	codeSubtaskMaxRounds: 25,
	codeStorePowershell: false,
	homeSeeded: false,
	codeLastRoot: '',
	codeLastWslDistro: '',
	codeNewWorktree: false,
	codeSidebarWidth: 240,
	chatSidebarWidth: 260,
	codeSidebarOpen: true,
	jobsSidebarWidth: 260,
	jobsOneAtATime: false,
	memoryEnabled: true,
	memoryConfirmWrites: true,
	skills: defaultSkills,
	// Image generation is entirely opt-in: 'none' means no process, no
	// download and no startup cost for anyone who never turns it on.
	musicBackendKind: 'none',
	musicToolchestBaseUrl: '',
	musicToolchestApiKeyId: null,
	musicToolchestModelId: '',
	musicAceBaseUrl: '',
	musicAceModel: '',
	musicDefaultDurationSec: 30,
	generationServers: [],
	imageModels: [],
	videoModels: [],
	imageUpscalers: [],
	videoUpscalers: [],
	upscalersSeeded: { image: false, video: false },
	codeHelpers: {},
	codeHelperConfig: {},
	videoEditingEnabled: false,
	videoFfmpegChoice: 'auto',
	videoMeltChoice: 'auto',
	videoFfmpegPath: '',
	videoFfprobePath: '',
	videoMeltPath: '',
	videoPreset: '1080p60',
	videoEditor: 'shotcut',
	videoIntroPath: '',
	videoOutroPath: '',
	videoEncoder: 'libx264',
	cameras: [],
	cameraTrustedServers: [],
	cameraEventRetentionDays: 7,
	cameraAlerts: defaultCameraAlerts
};

/** A new camera's watcher: off, all day, medium motion, -35 dBFS. Matches Rust's default. */
export const defaultWatcherConfig: WatcherConfig = {
	enabled: false,
	activeHours: null,
	motionSensitivity: 'medium',
	soundThresholdDb: -35
};

/**
 * Stored cameras, each with every field the current shape has: one saved
 * before a field existed gets its default, and anything that isn't a camera
 * is dropped.
 */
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

function load(): AppSettings {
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

function save(settings: AppSettings): void {
	try {
		persistItem(SETTINGS_KEY, JSON.stringify(settings));
	} catch {
		// ignore
	}
}

let settings = load();

export function getSettings(): AppSettings {
	return settings;
}

// Tells `getLiveSettings` readers that `commit` replaced the settings.
let notifySettingsChanged = () => {};
const subscribeToSettings = createSubscriber((update) => {
	notifySettingsChanged = update;
	return () => {
		notifySettingsChanged = () => {};
	};
});

/**
 * `getSettings`, but a `$derived` or template that reads it re-runs when the
 * settings change. Opt-in: `getSettings` stays untracked, so an effect that
 * reads settings and then writes them can't loop.
 */
export function getLiveSettings(): AppSettings {
	subscribeToSettings();
	return settings;
}

/**
 * The single write path. Every mutation goes through here so the stored
 * object is always plain data, whatever the caller passed in.
 */
function commit(next: AppSettings): void {
	// A patch (the Remote control API, an older script) may still write the
	// old remote fields; they move into the saved-server list here too.
	if (next.inferenceBackend && hasLegacyRemote(next.inferenceBackend)) {
		next = { ...next, inferenceBackend: migrateLegacyRemote(next.inferenceBackend) };
	}
	settings = snapshot(next);
	save(settings);
	notifySettingsChanged();
}

/**
 * A pop-out window's `storage` listener. Each window loads the settings once,
 * so this follows the changes another window writes, theme and accent among
 * them.
 */
export function followSettingsStorage(e: StorageEvent): void {
	if (e.key !== SETTINGS_KEY) return;
	reloadSettingsFromStorage();
	applyTheme();
	applyAccent();
}

/**
 * Read the settings again from storage. For a second window (a detached Code
 * window): each window loads them once, and without this one that later
 * wrote a setting would put back everything the main window changed since.
 */
export function reloadSettingsFromStorage(): void {
	settings = load();
	notifySettingsChanged();
}

export function updateSettings(partial: Partial<AppSettings>): void {
	commit({ ...settings, ...partial });
}

/**
 * Drop Settings → Image generation's fields from before the image model list, which an
 * older install still has stored. For `#lib/image/keys.ts`, once it has moved
 * their keys; nothing is written when none is there.
 */
export function forgetLegacyImageFields(): void {
	const stored = settings as AppSettings & LegacyImageFields;
	if (!LEGACY_IMAGE_FIELDS.some((f) => f in stored)) return;
	const next: Record<string, unknown> = { ...stored };
	for (const f of LEGACY_IMAGE_FIELDS) delete next[f];
	commit(next as unknown as AppSettings);
}

/** Turn a helper on or off (Settings → Code → Helpers). */
export function setCodeHelper(id: string, on: boolean): void {
	commit({ ...settings, codeHelpers: { ...settings.codeHelpers, [id]: on } });
}

/** Store one helper's own settings (Settings → Code → Helpers), whole. */
export function setCodeHelperConfig(id: string, value: unknown): void {
	commit({ ...settings, codeHelperConfig: { ...settings.codeHelperConfig, [id]: value } });
}

/** Replace the camera list (Settings → Cameras). The UI edits a working copy and saves it whole. */
export function setCameras(cameras: CameraConfig[]): void {
	commit({
		...settings,
		cameras: cameras.map((c) => ({ ...c, alerts: normalizeAlertConfig(c.alerts) }))
	});
}

/** Where camera alert emails go; addresses are cleaned and kept to five. */
export function getCameraAlerts(): CameraAlertsSettings {
	return settings.cameraAlerts;
}

export function setCameraAlerts(value: CameraAlertsSettings): void {
	commit({ ...settings, cameraAlerts: normalizeCameraAlerts(value) });
}

/** Replace the servers marked as the user's own for camera use. */
export function setCameraTrustedServers(urls: string[]): void {
	commit({ ...settings, cameraTrustedServers: urls });
}

/** Days the ambient log keeps an entry, 1 to 365; anything not a number keeps the current value. */
export function setCameraEventRetentionDays(days: number): void {
	if (!Number.isFinite(days)) return;
	commit({ ...settings, cameraEventRetentionDays: clampInt(days, 1, 365, Math.round) });
}

/**
 * Replace the full list of email accounts. The Settings UI edits a
 * working copy and calls this once on save.
 */
export function setEmailAccounts(accounts: EmailAccount[]): void {
	commit({
		...settings,
		integrations: {
			...settings.integrations,
			email: { accounts }
		}
	});
}

/**
 * Whether the email integration should be considered "active" for the
 * purposes of tool visibility. True iff there is at least one account
 * that the user has toggled `enabled`.
 */
export function hasEnabledEmailAccount(): boolean {
	return settings.integrations.email.accounts.some((a) => a.enabled);
}

/** An enabled account has Allow sending on. */
export function hasSendableEmailAccount(): boolean {
	return settings.integrations.email.accounts.some((a) => a.enabled && a.sendEnabled);
}

/**
 * Replace the full list of MCP servers. Mirrors `setEmailAccounts`: the
 * Settings UI edits a working copy and calls this once on save.
 */
export function setMcpServers(servers: McpServerConfig[]): void {
	commit({
		...settings,
		integrations: {
			...settings.integrations,
			mcp: { servers }
		}
	});
}

/**
 * Whether any MCP server should be running. Stricter than the email
 * equivalent: a server whose guided setup was abandoned halfway is enabled
 * but not startable, and starting it would fail at spawn on a credential the
 * user was never asked for.
 */
export function hasEnabledMcpServer(): boolean {
	return settings.integrations.mcp.servers.some((s) => s.enabled && s.setupComplete);
}

/**
 * The servers that should actually be started, in settings order.
 */
export function startableMcpServers(): McpServerConfig[] {
	return settings.integrations.mcp.servers.filter((s) => s.enabled && s.setupComplete);
}

/**
 * Replace the full list of calendar/contacts accounts. Mirrors
 * `setEmailAccounts`.
 */
export function setDavAccounts(accounts: DavAccount[]): void {
	commit({
		...settings,
		integrations: {
			...settings.integrations,
			dav: { accounts }
		}
	});
}

/**
 * Whether calendar tools should be visible. True iff an account is enabled and
 * has enough to authenticate — an account missing its password would fail at
 * the first request, and offering a tool that cannot work is worse than not
 * offering it.
 */
export function hasEnabledCalendarAccount(): boolean {
	// `null` means the account has never been checked, and counts as yes: a
	// user who never pressed Check must still get their calendar.
	return enabledDavAccounts().some((a) => a.hasCalendars !== false);
}

/**
 * Whether contact tools should be visible.
 *
 * Separate from the calendar check because an account can serve one protocol
 * and not the other — a calendar-only server must not offer contact tools that
 * can only fail.
 */
export function hasEnabledContactsAccount(): boolean {
	return enabledDavAccounts().some((a) => a.kind !== 'ics' && a.hasContacts !== false);
}

/**
 * The accounts a calendar query should fan out over: switched on, and holding
 * what they need to connect. The secret counts whether it is inline or in the
 * secret store (`passwordRef`) — the usual case since passwords moved there.
 * A calendar link needs nothing but its URL, which is that secret; a Google
 * account, its refresh token.
 */
export function enabledDavAccounts(): DavAccount[] {
	return settings.integrations.dav.accounts.filter((a) => {
		const hasSecret = !!(a.password || a.passwordRef);
		if (!a.enabled || !hasSecret) return false;
		// A link or a Google sign-in needs nothing but its secret.
		if (a.kind === 'ics' || a.kind === 'google') return true;
		return !!a.address.trim() && !!a.username.trim();
	});
}

export function updateSkills(partial: Partial<SkillsConfig>): void {
	commit({ ...settings, skills: { ...settings.skills, ...partial } });
}

/**
 * Merge a partial update into the inferenceBackend sub-object. Callers
 * shouldn't have to rebuild the full config just to flip one field.
 */
export function updateInferenceBackend(partial: Partial<InferenceBackendConfig>): void {
	const current = settings.inferenceBackend;
	commit({
		...settings,
		inferenceBackend: { ...current, ...partial }
	});
}

// --- Saved servers ---------------------------------------------------------
// Setters over `stores/savedServers.ts`, which holds the rules.

function changeServers(edit: (cfg: InferenceBackendConfig) => InferenceBackendConfig): void {
	const next = edit(settings.inferenceBackend);
	if (next !== settings.inferenceBackend) updateInferenceBackend(next);
}

/** Save the server at `url` (added when new), with `patch` applied. */
export function upsertServer(
	url: string,
	patch: Partial<Pick<SavedServer, 'name' | 'apiKeyId' | 'hidden'>> = {}
): void {
	changeServers((cfg) => withServer(cfg, url, patch));
}

export function removeServer(url: string): void {
	changeServers((cfg) => withoutServer(cfg, url));
}

export function renameServer(url: string, name: string): void {
	changeServers((cfg) => withServerName(cfg, url, name));
}

export function setServerKey(url: string, apiKeyId: string | null): void {
	changeServers((cfg) => withServerKey(cfg, url, apiKeyId));
}

/** Record a model's context size or vision; see `withFacts` for which wins. */
export function recordFacts(url: string, modelId: string, facts: FactsUpdate, how: FactsHow): void {
	changeServers((cfg) => withFacts(cfg, url, modelId, facts, how));
}

export function forgetModel(url: string, modelId: string): void {
	changeServers((cfg) => withoutModel(cfg, url, modelId));
}

// --- API key store -------------------------------------------------------

let keyCounter = 0;

/** Generate a stable-enough id for a new key entry. */
function newKeyId(): string {
	keyCounter++;
	return `key_${Date.now().toString(36)}_${keyCounter.toString(36)}`;
}

/** All stored API keys. */
export function getApiKeys(): StoredApiKey[] {
	return settings.apiKeys;
}

/** Look up a key's value by id. Returns undefined when not found. */
export function getApiKeyValue(id: string | null | undefined): string | undefined {
	if (!id) return undefined;
	const k = settings.apiKeys.find((k) => k.id === id);
	if (!k) return undefined;
	return k.value || (k.stored ? rememberedApiKey(id) : undefined);
}

/**
 * A referenced key that has no value this run because the secret store had
 * none or refused the read, with its name for the error. Null when the key
 * has a value, was never stored, or is not in the list.
 */
export function getApiKeyProblem(
	id: string | null | undefined
): { name: string; problem: ApiKeyProblem } | null {
	if (!id) return null;
	const k = settings.apiKeys.find((k) => k.id === id);
	if (!k?.stored || k.value || rememberedApiKey(id) !== undefined) return null;
	const problem = apiKeyProblem(id);
	return problem ? { name: k.name, problem } : null;
}

/** Add a new key and return its id. */
export function addApiKey(name: string, value: string): string {
	const id = newKeyId();
	commit({
		...settings,
		apiKeys: [...settings.apiKeys, { id, name: name.trim() || 'Untitled', value }]
	});
	return id;
}

/** Update an existing key's name and/or value. */
export function updateApiKey(
	id: string,
	patch: Partial<Pick<StoredApiKey, 'name' | 'value' | 'stored'>>
): void {
	commit({
		...settings,
		apiKeys: settings.apiKeys.map((k) => (k.id === id ? { ...k, ...patch } : k))
	});
}

/** Delete a key. Callers should clear any references to it first. */
export function deleteApiKey(id: string): void {
	commit({
		...settings,
		apiKeys: settings.apiKeys.filter((k) => k.id !== id)
	});
}

/**
 * Merge a partial update into the proxy sub-object.
 */
export function updateProxy(partial: Partial<ProxyConfig>): void {
	const current = settings.proxy;
	commit({
		...settings,
		proxy: { ...current, ...partial }
	});
}

/** Merge a partial update into the search proxy. */
export function updateSearchProxy(partial: Partial<SearchProxyConfig>): void {
	commit({
		...settings,
		searchProxy: { ...settings.searchProxy, ...partial }
	});
}

/**
 * The proxy web search, page fetches and image search use, as the Rust side
 * takes it: the network proxy under `'network'`, otherwise the search proxy's
 * own.
 */
export function getSearchProxy(): ProxyConfig {
	const sp = settings.searchProxy;
	if (sp.mode === 'network') return settings.proxy;
	return {
		mode: sp.mode === 'manual' ? 'manual' : 'none',
		url: sp.url,
		bypass: sp.bypass,
		passwordRef: sp.passwordRef
	};
}

export function applyTheme(theme?: ThemeMode): void {
	const mode = theme ?? settings.theme;
	const root = document.documentElement;
	root.removeAttribute('data-theme');
	if (mode === 'light') {
		root.setAttribute('data-theme', 'light');
	} else if (mode === 'dark') {
		root.setAttribute('data-theme', 'dark');
	}
}

/**
 * Stamp the accent-color choice onto the root element. Mirrors applyTheme:
 * the `data-accent` attribute selects the `--accent`/`--accent-contrast`
 * override block in +layout.svelte. Teal is the default token set, so it
 * uses no attribute.
 */
export function applyAccent(accent?: AccentColor): void {
	const value = accent ?? settings.accentColor;
	const root = document.documentElement;
	if (value === 'teal') {
		root.removeAttribute('data-accent');
	} else {
		root.setAttribute('data-accent', value);
	}
}

// ---- UI scale (browser-style zoom) ----

/** The browser zoom ladder — Ctrl/⌘ +/- walk it, Ctrl/⌘ 0 resets to 1. */
export const UI_SCALE_STEPS = [0.5, 0.67, 0.75, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2];

function closestScaleIndex(scale: number): number {
	let closest = 0;
	for (let i = 1; i < UI_SCALE_STEPS.length; i++) {
		if (Math.abs(UI_SCALE_STEPS[i] - scale) < Math.abs(UI_SCALE_STEPS[closest] - scale)) {
			closest = i;
		}
	}
	return closest;
}

/**
 * Apply the UI zoom factor to this webview. The engines expose a zoom API
 * but (outside WebView2) no built-in keybindings, so the layout's
 * Ctrl/⌘ +/-/0 handlers call this. setZoom is real full-content zoom —
 * WebKitGTK zoom-level on Linux, WKWebView pageZoom on macOS ≥ 11,
 * WebView2 ZoomFactor on Windows. In browser dev mode (no Tauri) it
 * rejects; fall back to CSS zoom, which is close enough for dev.
 */
export function applyUiScale(scale?: number): void {
	const raw = scale ?? settings.uiScale;
	const value = typeof raw === 'number' && raw >= 0.5 && raw <= 2 ? raw : 1;
	void getCurrentWebview()
		.setZoom(value)
		.catch(() => {
			document.documentElement.style.setProperty('zoom', String(value));
		});
}

/** Walk one step up (+1) or down (-1) the zoom ladder; persists + applies. */
export function stepUiScale(direction: 1 | -1): number {
	const idx = closestScaleIndex(settings.uiScale);
	const next = UI_SCALE_STEPS[Math.min(UI_SCALE_STEPS.length - 1, Math.max(0, idx + direction))];
	updateSettings({ uiScale: next });
	applyUiScale(next);
	return next;
}

export function resetUiScale(): void {
	updateSettings({ uiScale: 1 });
	applyUiScale(1);
}

/**
 * Returns chat_template_kwargs forwarded to the model's Jinja template.
 * `enable_thinking` toggles the reasoning/<think> block — driven by the
 * `thinkingEnabled` user setting (default on). Off skips the reasoning
 * block to save tokens; on improves quality on code-heavy and multi-step
 * tasks.
 *
 * Which kwarg (if any) applies is entirely the descriptor's business
 * (`reasoningMode`): OpenRouter and unrecognized remote models get nothing,
 * a toolchest backend gets its server-reported kwarg, local + recognized
 * remote Qwen get `enable_thinking`.
 *
 * Models that expose an effort axis (Qwen 3.8's `reasoning_effort`) get a
 * second key in the same object — the template reads it from inside its
 * `enable_thinking` branch, so it is an addition to the thinking kwarg, not a
 * replacement. Only levels the model advertises are ever sent; see
 * `resolveEffort`.
 *
 * `thinkingOverride` lets a caller (e.g. the Code tab) force reasoning on/off
 * for one turn regardless of the global setting, and `effortOverride` does the
 * same for the level (a job carries its own). `null`/`undefined` uses the
 * global `thinkingEnabled` / `reasoningEffort`.
 */
export function getChatTemplateKwargs(
	descriptor: BackendDescriptor,
	thinkingOverride?: boolean | null,
	effortOverride?: string | null
): Record<string, unknown> {
	const mode = descriptor.reasoningMode;
	if (mode.kind !== 'template-kwarg') return {};
	const thinking = thinkingOverride ?? settings.thinkingEnabled;
	const kwargs: Record<string, unknown> = { [mode.kwarg]: thinking };
	// Effort lives inside the template's thinking branch — with reasoning off
	// there is no block for it to shape, so sending it would be noise.
	const caps = descriptor.reasoningEffort;
	if (thinking && caps?.transport === 'template-kwarg' && caps.kwarg) {
		const effort = resolveEffort(caps, effortOverride);
		if (effort !== null) kwargs[caps.kwarg] = effort;
	}
	return kwargs;
}

/**
 * The effort level to send, or `null` for "send nothing, model default".
 *
 * A stored level that isn't in `caps.levels` resolves to `null`. Vocabularies
 * are per-model — Qwen 3.8 takes `low`/`medium`/`xhigh`, most OpenRouter
 * models take `none`/`low`/`medium`/`high` — and Qwen 3.8's template calls
 * `raise_exception` on an unknown value, which llama-server returns as a 500
 * for the whole turn. Dropping an unusable level costs one setting; sending it
 * costs the request.
 */
export function resolveEffort(caps: EffortCaps | null, override?: string | null): string | null {
	if (!caps) return null;
	const chosen = override ?? settings.reasoningEffort;
	if (!chosen) return null;
	return caps.levels.includes(chosen) ? chosen : null;
}

/**
 * The OpenRouter reasoning effort for the descriptor's model, or `null`
 * when the backend isn't OpenRouter / the model isn't reasoning-capable.
 * Returns the `{ effort }` value that `api.ts` injects as
 * `body.reasoning = { effort }` (the `reasoning` key is added by
 * `buildRequestBody`).
 *
 * When the user has disabled reasoning (via the global `thinkingEnabled`
 * toggle or a per-turn override) and the model is NOT `mandatory` reasoning,
 * we send `{ effort: 'none' }` to turn it off. For mandatory models we always
 * send the configured effort (the model rejects `'none'`).
 *
 * Note the asymmetry with `getChatTemplateKwargs`: with no level selected,
 * that one omits the kwarg entirely while this one falls back to the catalog's
 * `default_effort` (already resolved into `mode.effort`). Both preserve what
 * each backend did before the effort selector existed; changing OpenRouter's
 * wire shape here would be an unrelated behavior change.
 */
export function getOpenRouterReasoningParam(
	descriptor: BackendDescriptor,
	thinkingOverride?: boolean | null,
	effortOverride?: string | null
): { effort: string } | null {
	const mode = descriptor.reasoningMode;
	if (mode.kind !== 'openrouter-effort') return null;
	const thinking = thinkingOverride ?? settings.thinkingEnabled;
	if (!thinking && !mode.mandatory) {
		return { effort: 'none' };
	}
	// A per-turn override (a job's own level) outranks what the descriptor
	// resolved from the global setting; an unadvertised level falls back to it.
	return { effort: resolveEffort(descriptor.reasoningEffort, effortOverride) ?? mode.effort };
}

/**
 * Sampling overrides for a completion request. Every field is optional:
 * `undefined` means "don't send this parameter", letting the serving
 * backend's own default win (buildRequestBody omits undefined fields).
 * Known model families get fully-populated card-recommended values;
 * unrecognized remote models get none.
 */
export interface SamplingParams {
	temperature?: number;
	top_p?: number;
	top_k?: number;
	/**
	 * Unsloth/Qwen cards specify `min_p=0.0` (disabled) for every profile.
	 * We send it explicitly because llama.cpp defaults `min_p` to 0.05, which
	 * would otherwise silently override the recommendation.
	 */
	min_p?: number;
	presence_penalty?: number;
}

interface SamplingProfile {
	general: SamplingParams;
	coding: SamplingParams;
}

interface ModelSamplingProfiles {
	thinking: SamplingProfile;
	nonThinking: SamplingProfile;
}

/**
 * The tuned sampling-profile families we ship. `BackendDescriptor.samplingFamily`
 * is typed against this — the resolver in `#lib/inference/descriptor` is the
 * only code that maps model identities to a family.
 */
export type QwenSamplingFamily = 'qwen3.5' | 'qwen-dense-27b' | 'gemma4';

/**
 * Recommended sampling parameters per model family. Values are taken
 * verbatim from each model's published Unsloth/Qwen card ("We recommend the
 * following set of sampling parameters"). Every card specifies `min_p=0.0`
 * and `repetition_penalty=1.0` (disabled); we encode `min_p` explicitly and
 * leave repetition_penalty unset (1.0 is the no-op default). Keep these in
 * sync if a model is upgraded.
 *
 * The two-axis layout (thinking × {general, coding}) mirrors how the cards
 * group their recommendations; the agent loop picks `coding` when the
 * previous tool result indicates a code-editing context (a `<diagnostics>`
 * block, or a tool call against a Python file). The cards publish no
 * non-thinking *coding* profile, so that slot mirrors non-thinking general.
 *
 * Across the lineup the profiles are identical except the dense 27B, whose
 * card uses `presence_penalty=0.0` (not 1.5) for thinking/general — hence the
 * separate `qwen-dense-27b` family. Qwen 3.6 and 3.8 publish the same numbers
 * there, so one family covers both; the name is deliberately version-free so
 * the next dense 27B doesn't need a third one.
 */
// The published non-thinking profile is identical across the whole Qwen
// lineup — shared so the two families can't drift apart silently.
const QWEN_NONTHINKING: ModelSamplingProfiles['nonThinking'] = {
	general: { temperature: 0.7, top_p: 0.8, top_k: 20, min_p: 0.0, presence_penalty: 1.5 },
	coding: { temperature: 0.7, top_p: 0.8, top_k: 20, min_p: 0.0, presence_penalty: 1.5 }
};

const SAMPLING_PROFILES: Record<QwenSamplingFamily, ModelSamplingProfiles> = {
	// Qwen 3.5 4B/9B and Qwen 3.6 35B-A3B (sparse) — identical published profiles.
	'qwen3.5': {
		thinking: {
			general: { temperature: 1.0, top_p: 0.95, top_k: 20, min_p: 0.0, presence_penalty: 1.5 },
			coding: { temperature: 0.6, top_p: 0.95, top_k: 20, min_p: 0.0, presence_penalty: 0.0 }
		},
		nonThinking: QWEN_NONTHINKING
	},
	// Dense 27B (Qwen 3.6 and 3.8) — thinking/general uses presence_penalty 0.0.
	'qwen-dense-27b': {
		thinking: {
			general: { temperature: 1.0, top_p: 0.95, top_k: 20, min_p: 0.0, presence_penalty: 0.0 },
			coding: { temperature: 0.6, top_p: 0.95, top_k: 20, min_p: 0.0, presence_penalty: 0.0 }
		},
		nonThinking: QWEN_NONTHINKING
	},
	// Gemma 4 IT — published defaults (no presence_penalty, top_k=64).
	gemma4: {
		thinking: {
			general: { temperature: 1.0, top_p: 0.95, top_k: 64 },
			coding: { temperature: 1.0, top_p: 0.95, top_k: 64 }
		},
		nonThinking: {
			general: { temperature: 1.0, top_p: 0.95, top_k: 64 },
			coding: { temperature: 1.0, top_p: 0.95, top_k: 64 }
		}
	}
};

/**
 * Tell the settings layer which local GGUF is currently loaded. Called
 * from places that invoke `get_active_model_path` immediately before
 * starting the local sidecar, and from the Models settings card when
 * the user clicks Use. Safe to call with null to clear.
 *
 * Persists the basename to localStorage as `activeLocalModelFilename`
 * so the choice survives reloads — without this, the UI's "active"
 * badge and the layout's auto-start fall back to whatever
 * `find_any_model` returns from disk (effectively random), which is
 * what users hit before this persisted.
 */
export function setActiveLocalModel(filenameOrPath: string | null): void {
	if (!filenameOrPath) {
		if (settings.activeLocalModelFilename !== '') {
			commit({ ...settings, activeLocalModelFilename: '' });
		}
		return;
	}
	// Accept either a bare filename or a full path; strip the directory.
	const slash = Math.max(filenameOrPath.lastIndexOf('/'), filenameOrPath.lastIndexOf('\\'));
	const basename = slash >= 0 ? filenameOrPath.slice(slash + 1) : filenameOrPath;
	if (settings.activeLocalModelFilename !== basename) {
		commit({ ...settings, activeLocalModelFilename: basename });
	}
}

/**
 * Persisted filename (basename) of the model the user last activated.
 * Empty string if no choice has been recorded yet — callers should
 * fall back to a disk scan in that case. Also the resolver's input for
 * local model-family detection (see `#lib/inference/descriptor`).
 */
export function getActiveLocalModelFilename(): string {
	return settings.activeLocalModelFilename;
}

/**
 * Whether the user has dismissed the "recommended models changed" notice.
 * Shown in Settings → Models when their active model is a legacy one.
 */
export function getLegacyModelNoticeDismissed(): boolean {
	return settings.legacyModelNoticeDismissed;
}

export function setLegacyModelNoticeDismissed(dismissed: boolean): void {
	if (settings.legacyModelNoticeDismissed !== dismissed) {
		commit({ ...settings, legacyModelNoticeDismissed: dismissed });
	}
}

export type JobKeepAwake = 'all' | 'except-home' | 'never';

/** Settings → Notebooks. */
export interface NotebookSettings {
	/**
	 * Merge meaning-based results into notebook search. On downloads the
	 * embedding model Memory uses. Settings → Notebooks → Semantic search.
	 */
	semanticSearch: boolean;
	/**
	 * Max agent-loop iterations for one turn of a notebook's own chat.
	 * Settings → Notebooks → Max steps per turn. Higher than Chat's, since a
	 * notebook turn often researches and then writes rows.
	 */
	chatMaxIterations: number;
	/** Whether notebook chat enforces `chatMaxIterations` (false = unlimited). */
	chatMaxIterationsEnabled: boolean;
	/**
	 * The folder each notebook's chat works in, by notebook id, when the user
	 * picked one in the chat panel; see `notebooks/chatFolder.ts`.
	 */
	folders?: Record<string, string>;
}

/** Settings → General → Keep the computer awake; an unknown value reads as the default. */
export function getJobKeepAwake(): JobKeepAwake {
	const v = getLiveSettings().jobKeepAwake;
	return v === 'all' || v === 'never' ? v : 'except-home';
}

export type DeferTools = 'auto' | 'on' | 'off';

/** Settings → General → Load tools when needed; an unknown value reads as Auto. */
export function getDeferTools(): DeferTools {
	const v = settings.deferTools;
	return v === 'on' || v === 'off' ? v : 'auto';
}

export function getLeanMode(): boolean {
	return settings.leanMode;
}

export function setLeanMode(on: boolean): void {
	if (settings.leanMode !== on) {
		commit({ ...settings, leanMode: on });
	}
}

export function setLeanFileWrites(on: boolean): void {
	if (settings.leanFileWrites !== on) {
		commit({ ...settings, leanFileWrites: on });
	}
}

/** Never suggest the full app for `modelId` again (`lean/nudges.ts`). */
export function markLeanHinted(modelId: string | null): void {
	if (!modelId || settings.leanHintedModels.includes(modelId)) return;
	commit({ ...settings, leanHintedModels: [...settings.leanHintedModels, modelId] });
}

export interface SamplingOptions {
	/**
	 * True when the next completion is expected to involve writing or
	 * fixing code (e.g. the previous tool result contained a
	 * `<diagnostics>` block, or the model just ran Python). Selects the
	 * model family's coding profile when available.
	 */
	codeContext?: boolean;
	/**
	 * Force reasoning on/off for this resolution regardless of the global
	 * `thinkingEnabled` setting (the Code tab uses this for its per-tab
	 * reasoning toggle). `null`/`undefined` uses the global setting.
	 */
	thinkingEnabled?: boolean | null;
	/**
	 * Where this turn's sampling values come from. 'profile' (the default and
	 * the historical behavior) resolves discovered presets over the built-in
	 * family profile; 'server' sends nothing at all, leaving the serving
	 * backend's own configuration untouched; 'custom' sends exactly
	 * `samplingParams`. Set per job — see `#lib/agent/jobs/modelAdvanced`.
	 */
	samplingSource?: 'server' | 'profile' | 'custom';
	/** The values for `samplingSource: 'custom'`; ignored otherwise. */
	samplingParams?: SamplingParams | null;
}

/** Resolve the effective thinking state for a sampling/template call. */
function resolveThinking(override?: boolean | null): boolean {
	return override ?? settings.thinkingEnabled;
}

/** Built-in family-based sampling — the fallback when the backend doesn't
 * report its own recommendations (local mode, or any non-toolchest remote).
 * A backend without a resolved family (an unrecognized remote model) gets NO
 * sampling overrides — undefined fields are omitted from the request, so the
 * serving backend's own defaults win instead of Qwen's card values
 * (presence_penalty 1.5 et al.). The resolver maps unrecognized LOCAL models
 * to the default family, since local models all come from the managed lineup. */
function builtinSamplingParams(
	descriptor: BackendDescriptor,
	opts: SamplingOptions
): SamplingParams {
	if (descriptor.samplingFamily === null) {
		return {};
	}
	const profiles = SAMPLING_PROFILES[descriptor.samplingFamily];
	const mode = resolveThinking(opts.thinkingEnabled) ? profiles.thinking : profiles.nonThinking;
	return opts.codeContext ? mode.coding : mode.general;
}

/**
 * Pick the discovered toolchest preset that matches the current thinking /
 * code context, layered over the model's resolved `default`. Returns the
 * effective params, falling back to the built-in profile for any field the
 * server left unspecified.
 *
 * Preset selection mirrors how the built-in profiles are keyed:
 *   - thinking + code  → "thinking-coding" (then "thinking")
 *   - thinking         → "thinking"
 *   - non-thinking     → "non-thinking"
 */
function toolchestSamplingParams(
	descriptor: BackendDescriptor,
	caps: RemoteSamplingCaps,
	opts: SamplingOptions
): SamplingParams {
	const byName = (name: string) => caps.presets.find((p) => p.name === name);
	let preset: RemoteSamplingParams | undefined;
	if (resolveThinking(opts.thinkingEnabled)) {
		preset = (opts.codeContext ? byName('thinking-coding') : undefined) ?? byName('thinking');
	} else {
		preset = byName('non-thinking');
	}
	// Preset overrides the resolved default for whatever fields it carries.
	const merged: RemoteSamplingParams = { ...caps.default, ...(preset ?? {}) };
	const fallback = builtinSamplingParams(descriptor, opts);
	return {
		temperature: merged.temperature ?? fallback.temperature,
		top_p: merged.top_p ?? fallback.top_p,
		top_k: merged.top_k ?? fallback.top_k,
		min_p: merged.min_p ?? fallback.min_p,
		presence_penalty: merged.presence_penalty ?? fallback.presence_penalty
	};
}

export function getSamplingParams(
	descriptor: BackendDescriptor,
	opts: SamplingOptions = {}
): SamplingParams {
	// 'server' short-circuits everything: an empty object means every field is
	// omitted from the request body, so whatever the operator configured on
	// the serving side stands. Nothing below can reintroduce a value.
	if (opts.samplingSource === 'server') return {};
	const base =
		opts.samplingSource === 'custom'
			? (opts.samplingParams ?? {})
			: descriptor.discoveredSampling
				? toolchestSamplingParams(descriptor, descriptor.discoveredSampling, opts)
				: builtinSamplingParams(descriptor, opts);
	// OpenRouter speaks OpenAI's param set: it accepts `temperature` and
	// `top_p` but the docs don't guarantee `top_k` / `min_p` won't 400 on
	// stricter upstream providers. Omit both for OpenRouter entirely (safe;
	// the router supplies sensible defaults). `presence_penalty` is in the
	// OpenAI param set and is kept — but only for recognized families,
	// since `base` is already empty for unknown models. Applies to
	// hand-entered custom values too: a user-typed top_k must not 400 a run.
	if (descriptor.kind === 'openrouter') {
		return {
			temperature: base.temperature,
			top_p: base.top_p,
			presence_penalty: base.presence_penalty
		};
	}
	return base;
}

/**
 * The IMAGES block, or an empty string when the setting is off.
 *
 * Deliberately concrete on both sides. "Include relevant images where
 * appropriate" gets a 9B either ignoring the instruction entirely or pasting a
 * picture after every paragraph; naming the categories that qualify *and* the
 * ones that do not is what produces consistent behaviour. The three-image
 * ceiling is stated here and separately enforced in images/eligible, because
 * the prompt sets intent and only code can guarantee it.
 *
 * With image generation on, one more line: written before the model could
 * draw, the block read "the answer is about an animal" as "add found photos"
 * even when the answer was a fox it had just drawn. The line costs nothing
 * when there is no backend, because then there is no drawing tool to confuse.
 */
/** The IMAGES block. A lean turn draws nothing, so it gets no line about drawn pictures. */
/**
 * The IMAGES block. `drawn`: the turn has the image tools, so it is told a
 * picture it made is the answer's image.
 */
export function getIncludeImagesPrompt(opts: { lean?: boolean; drawn?: boolean } = {}): string {
	if (!settings.includeImages) return '';
	const drawn =
		opts.drawn && !opts.lean
			? '\n- A picture you drew, edited or upscaled is the image. Add no found ones unless the user asks.'
			: '';
	return `

IMAGES:
- Images add to a researched answer and never replace one: follow the SEARCH RULES first. Calling image_search is not research.
- When the answer is about something visual — a place, an animal, an object, a person, a plant, a building — add 1 to 3 images. Fewer is better.
- Do NOT include images for abstract or technical questions — code, maths, definitions, numbers, step-by-step instructions.
- Use an [Image: <url>] line from a fetched page, or the thumb_url from an image_search result. Never invent an image URL.
- Write each into the answer as ![short description](URL), right after the paragraph it illustrates. An image you do not write is never shown.${drawn}`;
}

export function getResponseFormatPrompt(): string {
	switch (settings.responseFormat) {
		case 'minimal':
			return 'Format your responses as plain text. Use short paragraphs. Do not use markdown formatting, tables, bullet points, or emojis.';
		case 'rich':
			return 'Format your responses using rich markdown. Use headings, bullet points, numbered lists, tables, bold, italic, and code blocks where appropriate. Use relevant emojis to make the response visually engaging and easy to scan.';
		case 'standard':
		default:
			return 'Format your responses using markdown where helpful (headings, bullet points, code blocks). Keep formatting clean and readable.';
	}
}

/** Whether a Brave Search key is configured, wherever it is kept. */
export function hasBraveApiKey(s: AppSettings = settings): boolean {
	return s.braveApiKey !== '' || s.braveApiKeySaved;
}
