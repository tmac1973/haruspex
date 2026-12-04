// Default values and step/token clamping helpers for AppSettings.

import { clampInt } from '#lib/utils/clampInt.ts';
import type { McpServerAccess } from '#lib/ipc/gen/McpServerAccess.ts';
import type { ProxyConfig } from '#lib/ipc/gen/ProxyConfig.ts';
import type { WatcherConfig } from '#lib/ipc/gen/WatcherConfig.ts';
import { defaultCameraAlerts } from '#lib/camera/alertConfig.ts';
import {
	defaultSkills,
	type AppSettings,
	type InferenceBackendConfig,
	type IntegrationsConfig,
	type SearchProxyConfig
} from '#lib/stores/settings/types.ts';

export const DEFAULT_MCP_ACCESS: Readonly<McpServerAccess> = Object.freeze({
	chat: true,
	code: true,
	shell: false
});

export const SETTINGS_KEY = 'haruspex-settings';

export const defaultInferenceBackend: InferenceBackendConfig = {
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

export const defaultIntegrations: IntegrationsConfig = {
	email: { accounts: [] },
	mcp: { servers: [], alwaysAllow: [] },
	dav: { accounts: [] }
};

export const defaultProxy: ProxyConfig = {
	mode: 'none',
	url: '',
	bypass: ''
};

export const defaultSearchProxy: SearchProxyConfig = {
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
export const LEGACY_MAX_RESPONSE_TOKENS_FILE_WRITE = 32768;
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

export const LEGACY_CODE_MAX_ITERATIONS = 40;
export const LEGACY_SHELL_MAX_ITERATIONS = 40;
export const LEGACY_CHAT_MAX_ITERATIONS = 10;

/** Clamp a configured step limit into [MIN_MAX_ITERATIONS, MAX_MAX_ITERATIONS]. */
export function clampStepLimit(setting: number | undefined, fallback: number): number {
	return typeof setting === 'number' && Number.isFinite(setting)
		? clampInt(setting, MIN_MAX_ITERATIONS, MAX_MAX_ITERATIONS)
		: fallback;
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

export const defaults: AppSettings = {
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
	ownerApiAllowShell: false,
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
