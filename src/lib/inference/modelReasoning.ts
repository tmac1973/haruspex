/**
 * Each model's own reasoning choice: saved with a saved server's model
 * (`remoteServers`), or with a local model by file name
 * (`localModelReasoning`). A turn's own choice outranks it, and Settings →
 * Inference → Model defaults fills what it leaves null. Rust resolves the
 * same in `resolve_override_from_db` (`inference/descriptor.rs`).
 */

import type { BackendOverride } from '#lib/api.ts';
import { modelFacts } from '#lib/stores/savedServers.ts';
import type { AppSettings, ModelReasoning } from '#lib/stores/settings.ts';

/** A choice with both fields present; a blank effort is none. */
export function normalizeReasoning(r: ModelReasoning | null | undefined): {
	thinking: boolean | null;
	effort: string | null;
} {
	return {
		thinking: typeof r?.thinking === 'boolean' ? r.thinking : null,
		effort: r?.effort?.trim() || null
	};
}

/**
 * The reasoning choice saved for the model a request runs on: the override's
 * model, else the Settings model (remote or local).
 */
export function modelReasoningFor(
	settings: AppSettings,
	override?: BackendOverride
): ModelReasoning {
	const inf = settings.inferenceBackend;
	if (override && override.baseUrl.trim()) {
		return normalizeReasoning(modelFacts(inf, override.baseUrl, override.modelId?.trim() ?? ''));
	}
	if (inf.mode === 'remote' && inf.remoteBaseUrl.trim()) {
		return normalizeReasoning(modelFacts(inf, inf.remoteBaseUrl, inf.remoteModelId));
	}
	return normalizeReasoning(settings.localModelReasoning?.[settings.activeLocalModelFilename]);
}

/**
 * One select's value for a choice: `''` for Model defaults, `'off'`, `'on'`
 * (thinking on at the default level) or an effort level (thinking on, at it).
 */
export function choiceOf(r: ModelReasoning | null | undefined): string {
	const { thinking, effort } = normalizeReasoning(r);
	if (thinking === false) return 'off';
	if (effort) return effort;
	return thinking === true ? 'on' : '';
}

/** The choice a select's value stands for; see `choiceOf`. */
export function reasoningOfChoice(value: string): {
	thinking: boolean | null;
	effort: string | null;
} {
	if (value === '') return { thinking: null, effort: null };
	if (value === 'off') return { thinking: false, effort: null };
	if (value === 'on') return { thinking: true, effort: null };
	return { thinking: true, effort: value };
}

/**
 * The options for a model's reasoning select: Model defaults, then its own
 * levels (or On when it lists none), then Off unless the model can't stop
 * reasoning. Off stands for a `none` level. A saved level the model no
 * longer lists stays, so the select shows what is saved.
 */
export function choiceOptions(
	levels: readonly string[],
	current: string,
	canTurnOff = true
): { value: string; label: string }[] {
	const own = levels.filter((l) => !(canTurnOff && l === 'none'));
	const on = own.map((l) => ({ value: l, label: l }));
	if (on.length === 0) on.push({ value: 'on', label: 'On' });
	const known = new Set(['', 'off', ...on.map((o) => o.value)]);
	if (!known.has(current)) on.push({ value: current, label: current });
	const off = canTurnOff ? [{ value: 'off', label: 'Off' }] : [];
	return [{ value: '', label: 'Model defaults' }, ...on, ...off];
}
