/**
 * Backend provider descriptor — ONE resolved, self-contained description of
 * the inference backend a request (or a whole agent turn) targets.
 *
 * `resolveBackendDescriptor` is the only place allowed to read the
 * `inferenceBackend` settings mode, OpenRouter catalog metadata, probe-derived
 * capability fields, and per-job `BackendOverride`s. Request-path code
 * (api.ts routing, sampling/template-kwarg resolution, the agent loop, the
 * inference queue) consumes the descriptor instead of branching on mode
 * strings — so a capability quirk like the Qwen-tuned sampling profile can
 * never again leak to a backend it wasn't resolved for (#172).
 *
 * The `'remote'` pseudo server status in `stores/llamaServer.svelte.ts` is NOT
 * part of this seam: it's a UI badge concern only.
 */

import type { BackendOverride } from '#lib/api.ts';
import { parseParamsB } from '#lib/agent/mcpBudget.ts';
import { isOpenRouterUrl, type OpenRouterModel } from '#lib/openrouter.ts';
import { PORTS, baseUrl } from '#lib/ports.ts';
import { getOpenRouterCatalog } from '#lib/stores/openrouterCatalog.svelte.ts';
import { localServerKey } from '#lib/inference/localServerKey.ts';
import { anthropicReasoning, isAnthropicUrl } from '#lib/inference/anthropic.ts';
import { modelFacts, serverKeyId } from '#lib/stores/savedServers.ts';
import { modelReasoningFor } from '#lib/inference/modelReasoning.ts';
import {
	getActiveLocalModelFilename,
	getApiKeyProblem,
	getApiKeyValue,
	getSettings,
	resolveEffort,
	type AppSettings,
	type InferenceBackendConfig,
	type ModelReasoning,
	type SavedModelFacts,
	type QwenSamplingFamily,
	type RemoteReasoningCaps,
	type RemoteSamplingCaps
} from '#lib/stores/settings.ts';

export type BackendKind = 'local' | 'remote' | 'openrouter' | 'anthropic';

/**
 * Capability tier driving model-strength-sensitive defaults (skill autonomy,
 * prompt strictness, search nudges) independently of local-vs-remote hosting.
 *
 * - `small-lean`: Lean Mode is on, or a small (<= 9B) model (e.g. Qwen 3.5 4B/9B,
 *   8 GB card models) that benefits from tighter guardrails and tool budgets.
 * - `medium`: > 9B local/remote models (Gemma 4 12B, Ternary Bonsai 27B Q2,
 *   Qwen 3.6 35B-A3B, Qwen 3.8 27B) and unnumbered medium/frontier models
 *   (Qwen 3.8 Flash, Claude, GPT).
 */
export type ModelCapabilityTier = 'small-lean' | 'medium';

/**
 * How the backend's reasoning / "thinking" mode is driven on the wire.
 *
 * - `template-kwarg`: llama.cpp-style `chat_template_kwargs` toggle (Qwen's
 *   `enable_thinking`, or the exact kwarg a llama-toolchest probe reported).
 * - `openrouter-effort`: OpenRouter's `{ reasoning: { effort } }` request
 *   param. `effort` is already resolved (user selection falling back to the
 *   model's default); `mandatory` mirrors the catalog flag — a mandatory
 *   model rejects `effort: "none"`.
 * - `none`: no known reasoning control — send nothing.
 */
export type ReasoningMode =
	| { kind: 'none' }
	| { kind: 'template-kwarg'; kwarg: string }
	| { kind: 'openrouter-effort'; effort: string; mandatory: boolean };

/**
 * How hard the model should think, when it exposes that as a separate axis
 * from on/off. Qwen 3.8's template reads a `reasoning_effort` variable from
 * *inside* its `enable_thinking` branch, so effort is an addition to the
 * thinking kwarg, never a replacement for it — and it has no `none` level.
 *
 * `levels` is the model's own vocabulary, and it is not advisory: Qwen 3.8's
 * template calls `raise_exception` for any value outside
 * `('xhigh', 'medium', 'low')`, which llama-server returns as a 500 for the
 * whole request. Every value sent on the wire must come from this list —
 * see `resolveEffort` in `stores/settings`.
 */
export interface EffortCaps {
	/** How the level travels: a chat-template kwarg, or OpenRouter's param. */
	transport: 'template-kwarg' | 'openrouter';
	/** Kwarg name for `template-kwarg` transport; null for OpenRouter. */
	kwarg: string | null;
	/** Exactly the levels this model accepts, in display order. */
	levels: string[];
	/** What the model does when no level is sent — labels the default option. */
	modelDefault: string | null;
	/** OpenRouter only: model always reasons, rejects `none`, effort locked. */
	mandatory: boolean;
}

/**
 * Every effort level any backend we know about accepts, cheapest first — the
 * union of Qwen 3.8's `low`/`medium`/`xhigh` and the `low`/`medium`/`high`
 * most OpenRouter reasoning models publish.
 *
 * Only for populating the Settings control when the *active* model publishes
 * no vocabulary of its own, so the user can still express a standing
 * preference that applies wherever it's understood. Never a source of truth
 * for what to send: `resolveEffort` validates against the active model's
 * advertised levels, so a level from this list that the model doesn't accept
 * is dropped rather than sent. `none` is deliberately absent — turning
 * reasoning off is the `thinkingEnabled` toggle's job, and Qwen 3.8 has no
 * such level.
 */
export const KNOWN_EFFORT_LEVELS = ['low', 'medium', 'high', 'xhigh'];

/**
 * Effort vocabulary for the models that ship one. Qwen 3.5 and 3.6 templates
 * have no `reasoning_effort` variable at all — only `enable_thinking` — so
 * they are deliberately absent rather than listed with an empty vocabulary.
 */
/**
 * Qwen4's template takes `xhigh`, `high`, `low` and `off`, defaulting to
 * `high`. `off` is left out: it means thinking off, which the thinking toggle
 * sends as `enable_thinking: false`, and the template raises an error when
 * the two are sent together.
 */
const QWEN4_EFFORT: EffortCaps = {
	transport: 'template-kwarg',
	kwarg: 'reasoning_effort',
	levels: ['low', 'high', 'xhigh'],
	modelDefault: 'high',
	mandatory: false
};

/** Spark-X2.6 takes `high` (its default) and `low`; no thinking is
 *  `enable_thinking: false`. */
const SPARK_EFFORT: EffortCaps = {
	transport: 'template-kwarg',
	kwarg: 'reasoning_effort',
	levels: ['low', 'high'],
	modelDefault: 'high',
	mandatory: false
};

const QWEN_38_EFFORT: EffortCaps = {
	transport: 'template-kwarg',
	kwarg: 'reasoning_effort',
	// Order is the template's own: cheapest first, its default last.
	levels: ['low', 'medium', 'xhigh'],
	modelDefault: 'xhigh',
	mandatory: false
};

export interface BackendDescriptor {
	kind: BackendKind;
	/** Capability tier used to scale prompts, nudges, and autonomous skills. */
	capabilityTier: ModelCapabilityTier;
	/** Base URL (no trailing slash, no /v1 suffix). Sidecar URL for local. */
	baseUrl: string;
	/** Resolved Bearer token (key-store reference wins over inline). */
	apiKey?: string;
	/**
	 * Set when the backend names a stored key that has no value this run:
	 * why, in words for the user. A request is refused rather than sent with
	 * no key, which the server would answer with a bare 401.
	 */
	apiKeyError?: string;
	/** Model id sent in requests; 'default' placeholder when unset/local. */
	modelId: string;
	/**
	 * Which tokenizer this backend counts with, for `context-budget`'s learned
	 * estimate correction: the local model's file, or a remote server and
	 * model. Absent on hand-built descriptors, which then share one.
	 */
	calibrationKey?: string;
	/** Context window (tokens) compaction/trimming should budget against. */
	contextSize: number;
	/** Whether the backend's model accepts image input. */
	vision: boolean;
	/**
	 * True when the tuned Qwen sampling profile AND the Qwen
	 * `enable_thinking` chat-template kwarg apply. Local models (all from the
	 * managed Qwen lineup — unrecognized local imports keep the default
	 * profile, preserving pre-descriptor behavior) and positively-identified
	 * remote Qwen ids. Nothing outside the resolver may test model names for
	 * this purpose.
	 */
	qwenTuning: boolean;
	/** Which tuned profile applies. Non-null iff `qwenTuning`. */
	samplingFamily: QwenSamplingFamily | null;
	/**
	 * Sampling recommendations discovered from the server (llama-toolchest
	 * probe). Overrides the built-in profiles when present; null when the
	 * backend was never probed, or its probe reported none.
	 */
	discoveredSampling: RemoteSamplingCaps | null;
	reasoningMode: ReasoningMode;
	/**
	 * Whether the model exposes a togglable reasoning mode at all. Drives the
	 * Settings "Reasoning mode" toggle visibility. Broader than
	 * `reasoningMode.kind !== 'none'`: a toolchest model can report a
	 * reasoning mechanism we can't drive via chat_template_kwargs.
	 */
	reasoningSupported: boolean;
	/**
	 * The model's effort vocabulary, or null when it has none — which is the
	 * case for most models, and is what hides the effort selector. Independent
	 * of `reasoningSupported`: a model can be togglable with no effort levels
	 * (every Qwen 3.5/3.6) or advertise a mechanism whose levels the server
	 * never enumerated (a toolchest model reporting bare `reasoning_effort`).
	 */
	reasoningEffort: EffortCaps | null;
	/** Whether the inference queue may admit parallel turns on this backend's lane. */
	allowParallel: boolean;
	/**
	 * How many turns this backend will genuinely run at once, when it says so.
	 * `null` means unknown — treated as unbounded, which is right for a hosted
	 * API whose concurrency is not ours to model, and wrong for a self-hosted
	 * server with a fixed slot count. Only meaningful when `allowParallel`.
	 */
	parallelSlots: number | null;
	/**
	 * The model id when the server runs each model as its own instance with
	 * its own slots (a llama-toolchest probe reported this model's count), so
	 * the inference queue gives the model a lane of its own. Null when turns
	 * for every model on `baseUrl` share one lane.
	 */
	laneModel: string | null;
	/** The model's own reasoning choice (`modelReasoning.ts`); absent when hand-built. */
	modelReasoning?: ModelReasoning;
}

/** What a recognized model identity implies. One entry per model shape. */
interface ModelTraits {
	family: QwenSamplingFamily;
	/** True for Qwen-family models; false for non-Qwen families like Gemma 4. */
	qwen: boolean;
	/** Null when the model's template exposes no effort levels. */
	effort: EffortCaps | null;
	/** Ships no vision projector, so the local server takes no images. */
	textOnly?: boolean;
}

/**
 * Model ids arrive in many spellings — `Qwen3.8-27B`, `qwen-3.8-27b`,
 * `unsloth-Qwen3.8-27B.IQ4_NL`, a bare GGUF filename. Normalizing away case
 * and separators means one pattern per model instead of one per spelling,
 * which is how a `qwen3.8` id previously matched none of the hand-written
 * `includes()` arms and silently lost both its tuned sampling and its
 * reasoning control (#195).
 */
function normalizeId(id: string): string {
	return id.toLowerCase().replace(/[.\-_ ]/g, '');
}

/**
 * Ordered: the dense-27B patterns must come before the generic family ones,
 * since `qwen38` is a prefix of `qwen3827b`.
 *
 * The dense 27B is the one Qwen model whose published thinking/general
 * presence_penalty differs (0.0 vs 1.5), so it gets its own profile;
 * everything else in the Qwen lineup (3.5 4B/9B, 3.6 35B-A3B) shares one.
 * Gemma 4 uses its own published profile (top_k=64, no presence_penalty).
 */
const MODEL_TRAITS: readonly (readonly [string, ModelTraits])[] = [
	['qwen4', { family: 'qwen4', qwen: true, effort: QWEN4_EFFORT }],
	['qwen3827b', { family: 'qwen-dense-27b', qwen: true, effort: QWEN_38_EFFORT }],
	// Ternary Bonsai 2.5 27B is Qwen 3.8 27B, quantized: its template and
	// published sampling are the dense 27B's, but no "qwen" is in its name.
	['bonsai25', { family: 'qwen-dense-27b', qwen: true, effort: QWEN_38_EFFORT }],
	['qwen3627b', { family: 'qwen-dense-27b', qwen: true, effort: null }],
	['qwen38', { family: 'qwen3.5', qwen: true, effort: QWEN_38_EFFORT }],
	['qwen36', { family: 'qwen3.5', qwen: true, effort: null }],
	['qwen35', { family: 'qwen3.5', qwen: true, effort: null }],
	['gemma4', { family: 'gemma4', qwen: false, effort: null }],
	['sparkx26', { family: 'spark', qwen: false, effort: SPARK_EFFORT, textOnly: true }]
];

/**
 * Map a model identity (local GGUF filename or remote model ID) to its
 * traits. Returns null when the model isn't from a recognized lineup. This is
 * the ONLY model-name sniffing in the codebase; it feeds the resolver and
 * nothing else.
 */
export function modelTraitsFromId(id: string | null | undefined): ModelTraits | null {
	if (!id) return null;
	const normalized = normalizeId(id);
	return MODEL_TRAITS.find(([pattern]) => normalized.includes(pattern))?.[1] ?? null;
}

/** Local models all come from the managed Qwen lineup — an unrecognized
 *  filename still gets the default profile (pre-descriptor behavior). */
const LOCAL_DEFAULT_FAMILY: QwenSamplingFamily = 'qwen3.5';

/** Trim whitespace and trailing slashes off a configured base URL. */
function normalizeBaseUrl(url: string | null | undefined): string {
	return (url ?? '').trim().replace(/\/+$/, '');
}

/** Resolve key material: key-store reference wins over the inline legacy key. */
function resolveApiKey(
	apiKeyId: string | null | undefined,
	inlineKey: string | null | undefined
): string | undefined {
	const key = (getApiKeyValue(apiKeyId) ?? inlineKey ?? '').trim();
	return key.length > 0 ? key : undefined;
}

/** Why `resolveApiKey` found nothing for a key the backend names, if it is that. */
function apiKeyError(
	apiKeyId: string | null | undefined,
	inlineKey: string | null | undefined
): string | undefined {
	if (resolveApiKey(apiKeyId, inlineKey)) return undefined;
	const p = getApiKeyProblem(apiKeyId);
	if (!p) return undefined;
	const where = 'Enter it again in Settings → API keys.';
	return p.problem === 'missing'
		? `The API key "${p.name}" is missing from the secret store. ${where}`
		: `Haruspex could not read the API key "${p.name}" from the secret store. ${where}`;
}

/**
 * The context window the GLOBAL backend implies: in remote mode the size
 * saved for the active server and model (`remoteServers`), else the local
 * setting. Also the fallback for overrides that don't carry their own size.
 */
function globalContextSize(settings: AppSettings): number {
	const inf = settings.inferenceBackend;
	if (inf.mode === 'remote') {
		const size = modelFacts(inf, inf.remoteBaseUrl, inf.remoteModelId)?.contextSize;
		if (typeof size === 'number' && size > 0) return size;
	}
	return settings.contextSize;
}

/**
 * Vision capability of the GLOBAL backend: local llama-server always can;
 * a remote model is assumed capable unless its saved entry says otherwise.
 */
function globalVision(settings: AppSettings): boolean {
	const inf = settings.inferenceBackend;
	if (inf.mode !== 'remote') return true;
	return modelFacts(inf, inf.remoteBaseUrl, inf.remoteModelId)?.vision !== false;
}

/**
 * Resolve the active backend into a descriptor. Pure function of the current
 * settings snapshot and the optional per-request override; no caching.
 *
 * - No override → the Settings backend (local sidecar, self-hosted remote,
 *   or OpenRouter). Remote mode with a blank URL resolves as local, matching
 *   the request routing.
 * - Override with a non-blank base URL → a descriptor built from the
 *   override's own fields. Model quirks (Qwen tuning, template kwargs,
 *   discovered sampling, OpenRouter reasoning effort) are resolved from the
 *   override's own data — its probe results when it carries them, else its
 *   model id — and never inherited from the global backend, so a job pointed
 *   at server X can't pick up server Y's tuning. Context size and vision fall
 *   back to the global values when the override doesn't carry its own
 *   (matching the pre-descriptor job runner).
 */
export function resolveBackendDescriptor(override?: BackendOverride): BackendDescriptor {
	const settings = getSettings();
	const modelReasoning = modelReasoningFor(settings, override);
	const effort = modelReasoning.effort ?? null;
	let d: BackendDescriptor;
	if (override && override.baseUrl.trim().length > 0) {
		d = resolveOverrideDescriptor(settings, override, effort);
	} else {
		const inf = settings.inferenceBackend;
		const remoteBase = inf.mode === 'remote' ? normalizeBaseUrl(inf.remoteBaseUrl) : '';
		d = remoteBase
			? resolveRemoteDescriptor(settings, inf, remoteBase, effort)
			: resolveLocalDescriptor(settings);
	}
	return { ...d, modelReasoning };
}

/** The local llama-server's stream count, clamped to what Rust accepts. */
function localParallelSlots(settings: AppSettings): number {
	const n = Math.floor(settings.localParallelSlots ?? 1);
	return Math.min(Math.max(Number.isFinite(n) ? n : 1, 1), 4);
}

/** Resolve whether a backend/model pair belongs to the small-lean or medium tier. */
function resolveCapabilityTier(
	settings: AppSettings,
	kind: BackendKind,
	modelIdentity: string | null | undefined
): ModelCapabilityTier {
	if (settings.leanMode) return 'small-lean';
	const id = (modelIdentity ?? '').trim();
	if (!id) return kind === 'local' ? 'small-lean' : 'medium';
	const paramsB = parseParamsB(id);
	if (paramsB !== null && paramsB <= 9) return 'small-lean';
	return 'medium';
}

function resolveLocalDescriptor(settings: AppSettings): BackendDescriptor {
	const activeFile = getActiveLocalModelFilename();
	const traits = modelTraitsFromId(activeFile || null);
	// Before the first startup resolution sets `activeLocalModelFilename`, keep
	// the default Qwen profile so the initial managed model behaves normally.
	// Once a concrete filename is known, unrecognized (non-Qwen, non-Gemma 4)
	// GGUFs get NO hardcoded Qwen sampling or `enable_thinking` kwarg so
	// llama-server's own defaults apply cleanly.
	const isBootstrap = activeFile.length === 0;
	const family = traits?.family ?? (isBootstrap ? LOCAL_DEFAULT_FAMILY : null);
	const qwenTuning = traits ? traits.qwen : isBootstrap;
	const hasTemplateThinking = traits !== null || isBootstrap;
	return {
		kind: 'local',
		capabilityTier: resolveCapabilityTier(settings, 'local', activeFile),
		baseUrl: baseUrl(PORTS.llama),
		apiKey: localServerKey(),
		// llama-server serves a single model and ignores the name.
		modelId: 'default',
		calibrationKey: `local:${activeFile || ''}`,
		contextSize: globalContextSize(settings),
		vision: !traits?.textOnly && globalVision(settings),
		qwenTuning,
		samplingFamily: family,
		discoveredSampling: null,
		reasoningMode: hasTemplateThinking
			? { kind: 'template-kwarg', kwarg: 'enable_thinking' }
			: { kind: 'none' },
		reasoningSupported: hasTemplateThinking,
		reasoningEffort: traits?.effort ?? null,
		// Settings → Inference → Parallel streams. Every stream has the full
		// context, so a lane admitting this many never starves one.
		allowParallel: localParallelSlots(settings) > 1,
		parallelSlots: localParallelSlots(settings),
		laneModel: null
	};
}

/**
 * Effort vocabulary for a chat-template backend: what the server enumerated,
 * falling back to what the model id implies.
 *
 * A server that names `reasoning_effort` without listing its levels has given
 * us a mechanism and no vocabulary. The id table is the only other source, and
 * when that misses too the answer is null — never a guessed list. Sending a
 * level the template doesn't recognize is not a degraded response, it is a
 * raised exception and a 500.
 */
function effortFromCaps(
	caps: RemoteReasoningCaps | null,
	traits: ModelTraits | null
): EffortCaps | null {
	const levels = caps?.effort_levels ?? [];
	if (caps?.supported && levels.length > 0) {
		return {
			transport: 'template-kwarg',
			kwarg:
				caps.toggle === 'reasoning_effort'
					? (caps.kwarg ?? 'reasoning_effort')
					: 'reasoning_effort',
			levels,
			modelDefault: caps.default_effort ?? null,
			mandatory: false
		};
	}
	return traits?.effort ?? null;
}

/** OpenRouter's catalog already carries the whole vocabulary. */
function effortFromOpenRouter(model: OpenRouterModel | null): EffortCaps | null {
	if (!model?.reasoning) return null;
	return {
		transport: 'openrouter',
		kwarg: null,
		levels: model.reasoning.supported_efforts,
		modelDefault: model.reasoning.default_effort,
		mandatory: model.reasoning.mandatory
	};
}

function resolveRemoteDescriptor(
	settings: AppSettings,
	inf: InferenceBackendConfig,
	remoteBase: string,
	modelEffort: string | null
): BackendDescriptor {
	// The caps saved with the active model come first: `remoteReasoning` is
	// the last probe's, and may be another model's after Saved servers → Use.
	const probedCaps =
		modelFacts(inf, inf.remoteBaseUrl, inf.remoteModelId)?.reasoningCaps ?? inf.remoteReasoning;
	const anthropic = inf.remoteBackendKind === 'anthropic' || isAnthropicUrl(remoteBase);
	const openrouter =
		!anthropic && (inf.remoteBackendKind === 'openrouter' || isOpenRouterUrl(remoteBase));
	const traits = modelTraitsFromId(inf.remoteModelId);
	const family = traits?.family ?? null;
	// Discovered capabilities are trusted only from a llama-toolchest probe;
	// every other backend kind keeps the built-in behavior.
	const toolchest = inf.remoteBackendKind === 'llama-toolchest';

	let reasoningMode: ReasoningMode = { kind: 'none' };
	let reasoningSupported = false;
	let reasoningEffort: EffortCaps | null = null;
	if (anthropic) {
		({ reasoningMode, reasoningSupported, reasoningEffort } = anthropicReasoning(
			probedCaps,
			modelEffort
		));
	} else if (openrouter) {
		// OpenRouter reasoning is driven by the `reasoning.effort` request
		// param, never llama.cpp chat_template_kwargs.
		const model = getOpenRouterCatalog()?.find((m) => m.id === inf.remoteModelId) ?? null;
		reasoningEffort = effortFromOpenRouter(model);
		if (model?.reasoning) {
			reasoningSupported = true;
			reasoningMode = {
				kind: 'openrouter-effort',
				effort: resolveEffort(reasoningEffort, modelEffort) ?? model.reasoning.default_effort,
				mandatory: model.reasoning.mandatory
			};
		}
	} else if (toolchest && probedCaps) {
		// Honor the model's discovered reasoning shape: drive the reported
		// kwarg, or send nothing when the toggle isn't chat_template_kwargs.
		const caps = probedCaps;
		reasoningSupported = caps.supported;
		if (caps.supported && caps.toggle === 'chat_template_kwargs' && caps.kwarg) {
			reasoningMode = { kind: 'template-kwarg', kwarg: caps.kwarg };
		}
		reasoningEffort = effortFromCaps(caps, traits);
	} else if (family !== null) {
		// A recognized remote Qwen wants the same enable_thinking kwarg as the
		// managed local lineup; an unrecognized remote model gets nothing.
		reasoningSupported = true;
		reasoningMode = { kind: 'template-kwarg', kwarg: 'enable_thinking' };
		reasoningEffort = traits?.effort ?? null;
	}

	const kind: BackendKind = anthropic ? 'anthropic' : openrouter ? 'openrouter' : 'remote';
	return {
		kind,
		capabilityTier: resolveCapabilityTier(settings, kind, inf.remoteModelId),
		baseUrl: remoteBase,
		apiKey: resolveApiKey(serverKeyId(inf, inf.remoteBaseUrl), inf.remoteApiKey),
		apiKeyError: apiKeyError(serverKeyId(inf, inf.remoteBaseUrl), inf.remoteApiKey),
		modelId: inf.remoteModelId || 'default',
		calibrationKey: `${remoteBase}|${inf.remoteModelId || 'default'}`,
		contextSize: globalContextSize(settings),
		vision: globalVision(settings),
		qwenTuning: traits?.qwen ?? false,
		samplingFamily: family,
		discoveredSampling: toolchest ? (inf.remoteSampling ?? null) : null,
		reasoningMode,
		reasoningSupported,
		reasoningEffort,
		allowParallel: inf.allowParallelInference,
		// Only a toolchest probe reports a slot count; everything else stays
		// unknown, which keeps today's unbounded behaviour for hosted APIs.
		parallelSlots: toolchest ? inf.remoteParallel : null,
		laneModel: toolchest && inf.remoteParallel !== null ? inf.remoteModelId || 'default' : null
	};
}

/**
 * How an override drives reasoning: what its server's probe reported, falling
 * back to the model-id guess when it was never probed.
 *
 * `supported` without a drivable mode is a real state, not a contradiction —
 * a server can report a reasoning mechanism (say `reasoning_effort`) that this
 * app cannot set through chat_template_kwargs. Sending `enable_thinking` at
 * such a server would be a guess that silently does nothing, which is exactly
 * how a whole overnight run ended up reasoning with no way to stop it.
 */
function overrideReasoning(
	caps: RemoteReasoningCaps | null,
	qwenKwargs: boolean
): { reasoningMode: ReasoningMode; reasoningSupported: boolean } {
	if (!caps) {
		return {
			reasoningMode: qwenKwargs
				? { kind: 'template-kwarg', kwarg: 'enable_thinking' }
				: { kind: 'none' },
			reasoningSupported: qwenKwargs
		};
	}
	const drivable = caps.supported && caps.toggle === 'chat_template_kwargs' && caps.kwarg;
	return {
		reasoningMode: drivable ? { kind: 'template-kwarg', kwarg: caps.kwarg! } : { kind: 'none' },
		reasoningSupported: caps.supported
	};
}

/**
 * An override's slots. When its last probe reported the model's own slot
 * count (only llama-toolchest does, one instance per model), that count is
 * the truth and the model gets its own lane, as it would from Settings.
 * Otherwise the override follows Settings' parallel toggle with no count.
 */
function overrideSlots(
	settings: AppSettings,
	override: BackendOverride,
	openrouter: boolean
): Pick<BackendDescriptor, 'allowParallel' | 'parallelSlots' | 'laneModel'> {
	const parallel = openrouter ? null : (override.discovered?.parallel ?? null);
	if (parallel === null) {
		return {
			allowParallel: settings.inferenceBackend.allowParallelInference,
			parallelSlots: null,
			laneModel: null
		};
	}
	return {
		allowParallel: parallel > 1,
		parallelSlots: parallel,
		laneModel: override.modelId?.trim() || 'default'
	};
}

/** An override's context size: its own, else its saved model's, else Settings'. */
function overrideContextSize(
	settings: AppSettings,
	override: BackendOverride,
	facts: SavedModelFacts | null
): number {
	if (typeof override.contextSize === 'number' && override.contextSize > 0) {
		return override.contextSize;
	}
	if (typeof facts?.contextSize === 'number' && facts.contextSize > 0) return facts.contextSize;
	return globalContextSize(settings);
}

/** An override's vision: its own, else its saved model's, else Settings'. */
function overrideVision(
	settings: AppSettings,
	override: BackendOverride,
	facts: SavedModelFacts | null
): boolean {
	if (typeof override.visionSupported === 'boolean') return override.visionSupported;
	if (typeof facts?.vision === 'boolean') return facts.vision;
	return globalVision(settings);
}

function resolveOverrideDescriptor(
	settings: AppSettings,
	override: BackendOverride,
	modelEffort: string | null
): BackendDescriptor {
	const base = normalizeBaseUrl(override.baseUrl);
	// What the override leaves blank comes from the saved server: its key, its
	// model's context size, vision and probed reasoning caps, then Settings as
	// before. A value the override carries itself always wins.
	const inf = settings.inferenceBackend;
	const modelId = override.modelId?.trim() || '';
	const facts = modelFacts(inf, base, modelId);
	const discoveredReasoning = override.discovered?.reasoning ?? facts?.reasoningCaps ?? null;
	const anthropic = isAnthropicUrl(base);
	const openrouter = isOpenRouterUrl(base);
	const traits = modelTraitsFromId(override.modelId);
	const family = traits?.family ?? null;
	// An override that carries no probe data falls back to the model id alone:
	// a Qwen override keeps the tuned profile + enable_thinking (mirroring the
	// remote-Qwen case), anything else gets server defaults.
	const qwenKwargs = !openrouter && family !== null;

	// OpenRouter is excluded from discovered reasoning: its reasoning is driven
	// by the `reasoning.effort` request param, never chat_template_kwargs, so a
	// discovered kwarg there would be sent to a server that ignores it.
	const claude = anthropic ? anthropicReasoning(discoveredReasoning, modelEffort) : null;
	const { reasoningMode, reasoningSupported } =
		claude ?? overrideReasoning(openrouter ? null : discoveredReasoning, qwenKwargs);

	// A per-job override has no OpenRouter catalog to consult, so an OpenRouter
	// override gets no effort vocabulary — the model's own default applies,
	// exactly as it did before this control existed. Everything else resolves
	// from its persisted probe caps, then its model id.
	const reasoningEffort = claude
		? claude.reasoningEffort
		: openrouter
			? null
			: effortFromCaps(discoveredReasoning, traits);

	const keyId = override.apiKeyId || (override.apiKey?.trim() ? null : serverKeyId(inf, base));

	const kind: BackendKind = anthropic ? 'anthropic' : openrouter ? 'openrouter' : 'remote';
	return {
		kind,
		capabilityTier: resolveCapabilityTier(settings, kind, modelId),
		baseUrl: base,
		apiKey: resolveApiKey(keyId, override.apiKey),
		apiKeyError: apiKeyError(keyId, override.apiKey),
		modelId: modelId || 'default',
		calibrationKey: `${base}|${modelId || 'default'}`,
		contextSize: overrideContextSize(settings, override, facts),
		vision: overrideVision(settings, override, facts),
		qwenTuning: traits?.qwen ?? false,
		samplingFamily: family,
		discoveredSampling: override.discovered?.sampling ?? null,
		reasoningMode,
		reasoningSupported,
		reasoningEffort,
		...overrideSlots(settings, override, openrouter)
	};
}
