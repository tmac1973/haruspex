/**
 * OpenRouter's reasoning, driven by `reasoning.effort`: from the catalog when
 * it is loaded, else from the levels saved with the model when it was picked
 * (`openRouterReasoningCaps`). Core, which has no catalog, reads the saved
 * ones the same way (`openrouter_info` in `inference/descriptor.rs`).
 */

import type { OpenRouterModel } from '#lib/openrouter.ts';
import { resolveEffort, type RemoteReasoningCaps } from '#lib/stores/settings.ts';
import type { EffortCaps, ReasoningMode } from '#lib/inference/descriptor.ts';

/** A catalog model's reasoning, as saved with it; null when it doesn't reason. */
export function openRouterReasoningCaps(model: OpenRouterModel): RemoteReasoningCaps | null {
	const r = model.reasoning;
	if (!r) return null;
	return {
		supported: true,
		default_enabled: r.default_enabled,
		toggle: 'effort',
		kwarg: null,
		effort_levels: r.supported_efforts,
		default_effort: r.default_effort,
		mandatory: r.mandatory
	};
}

/** The mode, support and effort caps for an OpenRouter model, or null. */
export function openRouterReasoning(
	model: OpenRouterModel | null,
	saved: RemoteReasoningCaps | null | undefined,
	modelEffort: string | null
): {
	reasoningMode: ReasoningMode;
	reasoningSupported: boolean;
	reasoningEffort: EffortCaps;
} | null {
	const caps = (model && openRouterReasoningCaps(model)) ?? saved ?? null;
	const levels = caps?.supported ? (caps.effort_levels ?? []) : [];
	if (!caps || levels.length === 0) return null;
	const mandatory = caps.mandatory ?? false;
	const modelDefault = caps.default_effort ?? levels[0];
	const reasoningEffort: EffortCaps = {
		transport: 'openrouter',
		kwarg: null,
		levels,
		modelDefault,
		mandatory
	};
	return {
		reasoningMode: {
			kind: 'openrouter-effort',
			effort: resolveEffort(reasoningEffort, modelEffort) ?? modelDefault,
			mandatory
		},
		reasoningSupported: true,
		reasoningEffort
	};
}
