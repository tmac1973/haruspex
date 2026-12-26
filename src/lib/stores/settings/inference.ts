// Inference backend, saved servers, reasoning effort, and sampling params.

import type { BackendDescriptor, EffortCaps } from '#lib/inference/descriptor.ts';
import {
	withFacts,
	withListedModels,
	withoutModel,
	withoutServer,
	withServer,
	withServerKey,
	withServerName,
	type FactsHow,
	type FactsUpdate
} from '#lib/stores/savedServers.ts';
import type {
	AppSettings,
	InferenceBackendConfig,
	QwenSamplingFamily,
	RemoteSamplingCaps,
	RemoteSamplingParams,
	SamplingOptions,
	SamplingParams,
	SavedServer
} from '#lib/stores/settings/types.ts';
import { clampStepLimit, defaults } from '#lib/stores/settings/defaults.ts';
import { commit, getSettings } from '#lib/stores/settings/state.ts';

/** Steps a Code-tab turn may take (`null` = unlimited). */
export function codeTurnMaxIterations(
	s: Pick<AppSettings, 'codeMaxIterations' | 'codeMaxIterationsEnabled'> = getSettings()
): number | null {
	if (!s.codeMaxIterationsEnabled) return null;
	return clampStepLimit(s.codeMaxIterations, defaults.codeMaxIterations);
}

export function updateInferenceBackend(partial: Partial<InferenceBackendConfig>): void {
	const current = getSettings().inferenceBackend;
	commit({
		...getSettings(),
		inferenceBackend: { ...current, ...partial }
	});
}

// --- Saved servers ---------------------------------------------------------
// Setters over `stores/savedServers.ts`, which holds the rules.

function changeServers(edit: (cfg: InferenceBackendConfig) => InferenceBackendConfig): void {
	const next = edit(getSettings().inferenceBackend);
	if (next !== getSettings().inferenceBackend) updateInferenceBackend(next);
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

/** Save what a probe of `url` reported for each saved model it lists; see `withListedModels`. */
export function recordListedModels(
	url: string,
	listed: readonly { id: string; facts: FactsUpdate }[]
): void {
	changeServers((cfg) => withListedModels(cfg, url, listed));
}

export function forgetModel(url: string, modelId: string): void {
	changeServers((cfg) => withoutModel(cfg, url, modelId));
}

/** Save how a local model reasons (by file name); both null forgets it. */
export function setLocalModelReasoning(
	filename: string,
	r: { thinking: boolean | null; effort: string | null }
): void {
	const name = filename.trim();
	if (!name) return;
	const all = { ...(getSettings().localModelReasoning ?? {}) };
	if (r.thinking === null && !r.effort) delete all[name];
	else all[name] = { thinking: r.thinking, effort: r.effort || null };
	commit({ ...getSettings(), localModelReasoning: all });
}

// --- API key store -------------------------------------------------------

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
 * remote Qwen get `enable_thinking`. A template with effort levels and no
 * switch (gpt-oss) gets the level alone.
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
	if (mode.kind !== 'template-kwarg' && !hasLevelsOnly(descriptor)) return {};
	const { thinking, effort: modelEffort } = turnReasoning(descriptor);
	const on = thinkingOverride ?? thinking;
	const kwargs: Record<string, unknown> =
		mode.kind === 'template-kwarg' ? { [mode.kwarg]: on } : {};
	const caps = descriptor.reasoningEffort;
	if (caps?.transport === 'template-kwarg' && caps.kwarg) {
		const effort = on
			? resolveEffort(caps, effortOverride ?? modelEffort)
			: effortWhenOff(descriptor);
		if (effort !== null) kwargs[caps.kwarg] = effort;
	}
	return kwargs;
}

/** True for a template that has effort levels and no thinking switch (gpt-oss). */
function hasLevelsOnly(descriptor: BackendDescriptor): boolean {
	return (
		descriptor.reasoningMode.kind === 'none' &&
		descriptor.reasoningSupported &&
		descriptor.reasoningEffort?.transport === 'template-kwarg'
	);
}

/**
 * The level a template is sent with reasoning off: `none` when it lists that,
 * since some stop thinking at nothing else (Hy4.1). Else one with no switch
 * gets its lowest level (servers list the lowest first), and one with a switch
 * gets nothing: its levels live inside the thinking branch that is now off.
 */
function effortWhenOff(descriptor: BackendDescriptor): string | null {
	const levels = descriptor.reasoningEffort?.levels ?? [];
	if (levels.includes('none')) return 'none';
	return hasLevelsOnly(descriptor) ? (levels[0] ?? null) : null;
}

/**
 * What a turn on `descriptor` reasons with when the turn names nothing: the
 * model's own choice (saved in Settings → Inference → Saved servers, or
 * Settings → Models), then Settings → Inference → Model defaults. A Shell
 * tab's Think toggle, a Code session's effort or a job's own choice outranks
 * it.
 */
export function turnReasoning(descriptor: Pick<BackendDescriptor, 'modelReasoning'> | null): {
	thinking: boolean;
	effort: string | null;
} {
	const s = getSettings();
	const own = descriptor?.modelReasoning;
	return {
		thinking: own?.thinking ?? s.thinkingEnabled,
		effort: own?.effort || s.reasoningEffort
	};
}

/**
 * How a turn on `descriptor` that chooses nothing will reason, for the status
 * badge: `'off'`, the effort level sent (or the model's own default), or null
 * when the model doesn't reason or names no level. Claude and a template with
 * levels only can't stop thinking, so off is their lowest level.
 */
export function reasoningInUse(descriptor: BackendDescriptor): string | null {
	const mode = descriptor.reasoningMode;
	const levelsOnly = hasLevelsOnly(descriptor);
	if (mode.kind === 'none' && !levelsOnly) return null;
	const { thinking, effort } = turnReasoning(descriptor);
	if (!thinking && levelsOnly) {
		const level = effortWhenOff(descriptor);
		return level === 'none' ? 'off' : level;
	}
	if (!thinking && !(mode.kind === 'openrouter-effort' && mode.mandatory)) {
		return descriptor.kind === 'anthropic' ? 'low' : 'off';
	}
	return effortInUse(descriptor, effort);
}

/**
 * The effort level a turn on `descriptor` that chooses none reasons at, when
 * it reasons: the level sent, else the model's own default, else null. A
 * Model defaults level the model doesn't publish is never sent, so it never
 * shows here.
 */
export function defaultEffort(descriptor: BackendDescriptor): string | null {
	return effortInUse(descriptor, turnReasoning(descriptor).effort);
}

function effortInUse(descriptor: BackendDescriptor, effort: string | null): string | null {
	const mode = descriptor.reasoningMode;
	const caps = descriptor.reasoningEffort;
	const level = resolveEffort(caps, effort);
	if (level) return level;
	return mode.kind === 'openrouter-effort' ? mode.effort : (caps?.modelDefault ?? null);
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
	const chosen = override ?? getSettings().reasoningEffort;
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
 * we send `{ effort: 'none' }` to turn it off, or nothing when the model
 * doesn't list that level. For mandatory models we always send the configured
 * effort (the model rejects `'none'`).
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
	const own = turnReasoning(descriptor);
	const thinking = thinkingOverride ?? own.thinking;
	if (!thinking && !mode.mandatory) {
		// Only where it is listed: a model that must reason refuses it, and a job
		// saved before `mandatory` was kept can't say so. Claude's adapter makes
		// it the lowest level.
		const takesNone =
			descriptor.kind === 'anthropic' || descriptor.reasoningEffort?.levels.includes('none');
		return takesNone ? { effort: 'none' } : null;
	}
	// A per-turn override (a job's own level) outranks the model's own, then
	// Model defaults; an unadvertised level falls back to the descriptor's.
	return {
		effort: resolveEffort(descriptor.reasoningEffort, effortOverride ?? own.effort) ?? mode.effort
	};
}

/**
 * Sampling overrides for a completion request. Every field is optional:
 * `undefined` means "don't send this parameter", letting the serving
 * backend's own default win (buildRequestBody omits undefined fields).
 * Known model families get fully-populated card-recommended values;
 * unrecognized remote models get none.
 */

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
	// Qwen4 35B-A3B — its card gives one thinking profile, with no separate
	// numbers for code.
	qwen4: {
		thinking: {
			general: { temperature: 1.0, top_p: 0.95, top_k: 20, min_p: 0.0, presence_penalty: 0.0 },
			coding: { temperature: 1.0, top_p: 0.95, top_k: 20, min_p: 0.0, presence_penalty: 0.0 }
		},
		nonThinking: QWEN_NONTHINKING
	},
	// Spark-X2.6 — its card's one profile, top-k off, thinking or not.
	spark: {
		thinking: {
			general: { temperature: 1.0, top_p: 0.95, top_k: 0, min_p: 0.0, presence_penalty: 0.0 },
			coding: { temperature: 1.0, top_p: 0.95, top_k: 0, min_p: 0.0, presence_penalty: 0.0 }
		},
		nonThinking: {
			general: { temperature: 1.0, top_p: 0.95, top_k: 0, min_p: 0.0, presence_penalty: 0.0 },
			coding: { temperature: 1.0, top_p: 0.95, top_k: 0, min_p: 0.0, presence_penalty: 0.0 }
		}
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
 * Tell the getSettings() layer which local GGUF is currently loaded. Called
 * from places that invoke `get_active_model_path` immediately before
 * starting the local sidecar, and from the Models getSettings() card when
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
		if (getSettings().activeLocalModelFilename !== '') {
			commit({ ...getSettings(), activeLocalModelFilename: '' });
		}
		return;
	}
	// Accept either a bare filename or a full path; strip the directory.
	const slash = Math.max(filenameOrPath.lastIndexOf('/'), filenameOrPath.lastIndexOf('\\'));
	const basename = slash >= 0 ? filenameOrPath.slice(slash + 1) : filenameOrPath;
	if (getSettings().activeLocalModelFilename !== basename) {
		commit({ ...getSettings(), activeLocalModelFilename: basename });
	}
}

/**
 * Persisted filename (basename) of the model the user last activated.
 * Empty string if no choice has been recorded yet — callers should
 * fall back to a disk scan in that case. Also the resolver's input for
 * local model-family detection (see `#lib/inference/descriptor`).
 */
export function getActiveLocalModelFilename(): string {
	return getSettings().activeLocalModelFilename;
}

/**
 * Whether the user has dismissed the "recommended models changed" notice.
 * Shown in Settings → Models when their active model is a legacy one.
 */

function resolveThinking(override?: boolean | null): boolean {
	return override ?? getSettings().thinkingEnabled;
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
