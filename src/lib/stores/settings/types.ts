// Domain types for Haruspex application settings.

import type { ToolChoice } from '#lib/ipc/gen/ToolChoice.ts';
import type { SpeechModel } from '#lib/ipc/gen/SpeechModel.ts';
import type { SpeechLanguage } from '#lib/audio/speechChoice.ts';
import type { OpenRouterKeyStatus } from '#lib/openrouter.ts';
import type { EmailAccount } from '#lib/ipc/gen/EmailAccount.ts';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import type { ImageModelEntry } from '#lib/image/types.ts';
import type { VideoModelEntry } from '#lib/videogen/types.ts';
import type { UpscalerEntry } from '#lib/upscale/types.ts';
import type { MusicModelEntry } from '#lib/music/types.ts';
import type { SoundModelEntry } from '#lib/sound/types.ts';
import type { Model3dEntry } from '#lib/model3d/types.ts';
import type { VideoPreset } from '#lib/video/types.ts';
import type { Format } from '#lib/ipc/gen/Format.ts';
import type { DavAccount } from '#lib/ipc/gen/DavAccount.ts';
import type { CameraConfig } from '#lib/ipc/gen/CameraConfig.ts';
import type { PeerConfig } from '#lib/ipc/gen/PeerConfig.ts';
import type { CameraAlertsSettings } from '#lib/camera/alertConfig.ts';
import type { EmailProvider } from '#lib/ipc/gen/EmailProvider.ts';
import type { ProxyConfig } from '#lib/ipc/gen/ProxyConfig.ts';
import type { SandboxNetAccess } from '#lib/ipc/gen/SandboxNetAccess.ts';
import type { TlsMode } from '#lib/ipc/gen/TlsMode.ts';
import type { ShellSelection } from '#lib/ipc/gen/ShellSelection.ts';
import type { ModelReasoning } from '#lib/ipc/gen/ModelReasoning.ts';

export type { ModelReasoning };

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
	| 'llama-toolchest'
	| 'llama-server'
	| 'openai-compat'
	| 'ollama'
	| 'bedrock'
	| 'anthropic'
	| 'openrouter'
	| null;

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
	/** The model refuses to stop reasoning (OpenRouter's `mandatory`). */
	mandatory?: boolean;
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
	/**
	 * What a probe said about the model's reasoning: its effort levels and
	 * default. Absent on entries saved before it was kept.
	 */
	reasoningCaps?: RemoteReasoningCaps | null;
	/** The model's own reasoning on/off; null takes Model defaults. */
	thinking?: boolean | null;
	/** The model's own effort level; null takes Model defaults. */
	effort?: string | null;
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

/** One MCP tool the user chose Always allow for. */
export interface McpAlwaysAllow {
	serverId: string;
	/** The tool's own name, without the `mcp__server__` prefix. */
	toolName: string;
}

export interface McpIntegrationConfig {
	servers: McpServerConfig[];
	/**
	 * Tools that run without asking. Kept here rather than in the window's
	 * storage so a turn core runs on its own (Shell, a job, no window) asks
	 * as the window would (`haruspex-core` `tools::mcp`).
	 */
	alwaysAllow: McpAlwaysAllow[];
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
	 * `auto`: on, but for the `small-lean` tier (lean mode, or a model of 9B or
	 * smaller), which follows "notice, load, then follow" poorly. `/name` works
	 * in every case.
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
export function booleanRecord(value: unknown): Record<string, boolean> {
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

export function migrateTrustedRepos(repos: Record<string, unknown>): Record<string, RepoTrust> {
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
	/** Allow remote browsers to use the Shell tab (interactive PTY + Shell AI) on this host. */
	ownerApiAllowShell: boolean;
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
	/** What hears voice input: Cohere's Nano, or whisper large-v3-turbo (more
	 *  languages, the file the video tools download). */
	speechModel: SpeechModel;
	/** The language Nano is told to expect. Each server user has their own. */
	speechLanguage: SpeechLanguage;
	/**
	 * What conversations speak with: `pocket:<preset>`, `saved:<id>` for a
	 * saved voice, or `kokoro` for `ttsVoice`. Rust reads it
	 * (`pocket_tts::VoiceChoice`), and takes the default for one that is gone.
	 */
	conversationVoice: string;
	/**
	 * A spoken conversation reads whole replies aloud, tables and lists too, for
	 * someone who can't see the screen. Core also reads it, to tell the model
	 * (`prompts::spoken`).
	 */
	conversationReadAll: boolean;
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
	 * Each local model's own reasoning choice, by file name, set in Settings →
	 * Models. A field left null takes Settings → Inference → Model defaults.
	 */
	localModelReasoning: Record<string, ModelReasoning>;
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
	 * Code tab: when true, a session's file tools may read and write files
	 * outside its folder. A session can choose for itself (its Extras menu);
	 * this is what one that hasn't gets. Off by default.
	 */
	codeOutsideFolder: boolean;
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
	 * The music models the music tools use, in the order they are tried (see
	 * `#lib/music/entries.ts`), edited in Settings → Music generation. An install
	 * from before the list is seeded once from its old single-backend fields
	 * (`#lib/music/fields.ts`).
	 */
	musicModels: MusicModelEntry[];
	/** A song's length when the request names none, in seconds (5–240). */
	musicDefaultDurationSec: number;
	/**
	 * The sound models `generate_sound` uses, in the order it tries them (see
	 * `#lib/sound/entries.ts`), edited in Settings → Sound effects. Rust reads
	 * the same list and runs the tool.
	 */
	soundModels: SoundModelEntry[];
	/**
	 * The models `generate_3d_model` uses, in the order it tries them, and the
	 * ones `rig_3d_model` does (see `#lib/model3d/entries.ts`), edited in
	 * Settings → 3D generation. Rust reads the same lists and runs the tools.
	 */
	model3dModels: Model3dEntry[];
	rigModels: Model3dEntry[];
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
	/** The folder New project makes its folders in; '' until one is chosen. */
	codeProjectsFolder: string;
	/** Windows: the WSL distro `codeProjectsFolder` is in; '' for this PC. */
	codeProjectsWslDistro: string;
	/** Code tab: which side of the New session dialog the last start used. */
	codeNewSessionMode: 'new' | 'existing';
	/** Code tab: where the last new project deploys. */
	codeLastDeploy: 'nowhere' | 'app_toolchest';
	/** Code tab: the App Toolchest template the last new app used; '' for none. */
	codeLastTemplate: string;
	/** A server with users: how many App Toolchest apps each may have. */
	deployMaxAppsPerUser: number;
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

export type QwenSamplingFamily = 'qwen3.5' | 'qwen-dense-27b' | 'qwen4' | 'gemma4' | 'spark';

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

export type DeferTools = 'auto' | 'on' | 'off';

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
