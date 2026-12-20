/**
 * The Anthropic API as a backend: told by its host, and driven by the effort
 * levels its probe saved. Core's inference client does the Messages API
 * translation; this side only resolves the descriptor.
 */

import { resolveEffort, type RemoteReasoningCaps } from '#lib/stores/settings.ts';
import type { EffortCaps, ReasoningMode } from '#lib/inference/descriptor.ts';

/** True when `baseUrl` points at the Anthropic API (`api.anthropic.com`). */
export function isAnthropicUrl(baseUrl: string): boolean {
	const lower = baseUrl.trim().toLowerCase();
	const rest = lower.includes('://') ? lower.slice(lower.indexOf('://') + 3) : lower;
	return rest.split(/[/:]/)[0] === 'api.anthropic.com';
}

/**
 * Reasoning for an Anthropic model, from what its probe saved. Effort goes
 * out as `reasoning.effort`, which core's adapter turns into Claude's
 * `output_config.effort`. Not `mandatory`, so thinking off sends `none`,
 * which the adapter makes the lowest level: current Claude models can't stop
 * thinking.
 */
export function anthropicReasoning(
	caps: RemoteReasoningCaps | null,
	modelEffort: string | null = null
): {
	reasoningMode: ReasoningMode;
	reasoningSupported: boolean;
	reasoningEffort: EffortCaps | null;
} {
	const levels = caps?.supported ? (caps.effort_levels ?? []) : [];
	if (!caps || levels.length === 0) {
		return { reasoningMode: { kind: 'none' }, reasoningSupported: false, reasoningEffort: null };
	}
	const reasoningEffort: EffortCaps = {
		transport: 'openrouter',
		kwarg: null,
		levels,
		modelDefault: caps.default_effort ?? null,
		mandatory: false
	};
	return {
		reasoningMode: {
			kind: 'openrouter-effort',
			effort: resolveEffort(reasoningEffort, modelEffort) ?? caps.default_effort ?? 'high',
			mandatory: false
		},
		reasoningSupported: true,
		reasoningEffort
	};
}
