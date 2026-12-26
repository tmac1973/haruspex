import { describe, it, expect, beforeEach } from 'vitest';
import {
	defaultEffort,
	getChatTemplateKwargs,
	getOpenRouterReasoningParam,
	reasoningInUse,
	recordFacts,
	setActiveLocalModel,
	setLocalModelReasoning,
	turnReasoning,
	updateInferenceBackend,
	updateSettings,
	type RemoteReasoningCaps
} from '#lib/stores/settings.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import { modelEffortLevels } from '#lib/inference/modelEffortLevels.ts';
import { choiceOf, choiceOptions, reasoningOfChoice } from '#lib/inference/modelReasoning.ts';

const CLAUDE = 'https://api.anthropic.com';
const QWEN38 = 'unsloth-Qwen3.8-27B-IQ4_NL.gguf';

const claudeCaps: RemoteReasoningCaps = {
	supported: true,
	default_enabled: true,
	toggle: 'effort',
	kwarg: null,
	effort_levels: ['low', 'medium', 'high', 'xhigh', 'max'],
	default_effort: 'high'
};

beforeEach(() => {
	updateSettings({ thinkingEnabled: true, reasoningEffort: 'max', localModelReasoning: {} });
	updateInferenceBackend({
		mode: 'local',
		remoteBaseUrl: '',
		remoteServers: [],
		remoteModelId: '',
		remoteBackendKind: null,
		remoteReasoning: null
	});
	setActiveLocalModel(QWEN38);
});

function useClaude(model: string): void {
	updateInferenceBackend({
		mode: 'remote',
		remoteBaseUrl: CLAUDE,
		remoteModelId: model,
		remoteBackendKind: 'anthropic'
	});
}

describe('a select value for a reasoning choice', () => {
	it('round-trips every choice', () => {
		for (const value of ['', 'off', 'on', 'medium']) {
			expect(choiceOf(reasoningOfChoice(value))).toBe(value);
		}
		expect(reasoningOfChoice('medium')).toEqual({ thinking: true, effort: 'medium' });
		expect(choiceOf({ thinking: null, effort: '  ' })).toBe('');
	});

	it("offers the model's own levels, or On when it lists none", () => {
		expect(choiceOptions(['low', 'high'], '').map((o) => o.value)).toEqual([
			'',
			'low',
			'high',
			'off'
		]);
		expect(choiceOptions([], '').map((o) => o.value)).toEqual(['', 'on', 'off']);
		// A saved level the model no longer lists stays visible.
		expect(choiceOptions(['low'], 'max').map((o) => o.value)).toContain('max');
	});

	it('takes levels from the probe, else from what Haruspex knows of the model', () => {
		expect(modelEffortLevels('claude-opus-5-5', claudeCaps)).toEqual(claudeCaps.effort_levels);
		expect(modelEffortLevels(QWEN38, null)).toEqual(['low', 'medium', 'xhigh']);
		expect(modelEffortLevels('mystery-model', null)).toEqual([]);
	});
});

describe('a saved model reasons its own way', () => {
	it('outranks Model defaults on the Settings model', () => {
		recordFacts(CLAUDE, 'claude-sonnet-5-5', { reasoningCaps: claudeCaps }, 'pressed-probe');
		recordFacts(CLAUDE, 'claude-sonnet-5-5', { thinking: true, effort: 'medium' }, 'manual');
		useClaude('claude-sonnet-5-5');
		const d = resolveBackendDescriptor();
		expect(d.modelReasoning).toEqual({ thinking: true, effort: 'medium' });
		// The saved caps drive it though the last probe's are gone.
		expect(d.reasoningMode).toEqual({
			kind: 'openrouter-effort',
			effort: 'medium',
			mandatory: false
		});
		expect(getOpenRouterReasoningParam(d)).toEqual({ effort: 'medium' });
		expect(turnReasoning(d)).toEqual({ thinking: true, effort: 'medium' });
		expect(reasoningInUse(d)).toBe('medium');
	});

	it('leaves a model with no choice on Model defaults', () => {
		recordFacts(CLAUDE, 'claude-opus-5-5', { reasoningCaps: claudeCaps }, 'pressed-probe');
		useClaude('claude-opus-5-5');
		const d = resolveBackendDescriptor();
		expect(turnReasoning(d)).toEqual({ thinking: true, effort: 'max' });
		expect(reasoningInUse(d)).toBe('max');
		updateSettings({ thinkingEnabled: false });
		expect(reasoningInUse(resolveBackendDescriptor())).toBe('low');
	});

	it('is never changed by a probe', () => {
		recordFacts(CLAUDE, 'claude-opus-5-5', { thinking: false, effort: null }, 'manual');
		recordFacts(CLAUDE, 'claude-opus-5-5', { thinking: true, effort: 'max' }, 'pressed-probe');
		useClaude('claude-opus-5-5');
		expect(resolveBackendDescriptor().modelReasoning).toEqual({ thinking: false, effort: null });
	});

	it("applies to a job's override on that model", () => {
		recordFacts(CLAUDE, 'claude-haiku-5-5', { reasoningCaps: claudeCaps }, 'pressed-probe');
		recordFacts(CLAUDE, 'claude-haiku-5-5', { thinking: true, effort: 'low' }, 'manual');
		const d = resolveBackendDescriptor({ baseUrl: `${CLAUDE}/v1`, modelId: 'claude-haiku-5-5' });
		expect(d.kind).toBe('anthropic');
		expect(d.reasoningSupported).toBe(true);
		expect(d.reasoningMode).toEqual({ kind: 'openrouter-effort', effort: 'low', mandatory: false });
	});
});

describe('a local model reasons its own way, by file name', () => {
	it('sends its own effort to the template', () => {
		setLocalModelReasoning(QWEN38, { thinking: null, effort: 'low' });
		const d = resolveBackendDescriptor();
		expect(getChatTemplateKwargs(d)).toEqual({ enable_thinking: true, reasoning_effort: 'low' });
		expect(reasoningInUse(d)).toBe('low');
		// A turn's own choice still wins.
		expect(getChatTemplateKwargs(d, false)).toEqual({ enable_thinking: false });
		expect(getChatTemplateKwargs(d, true, 'xhigh')).toEqual({
			enable_thinking: true,
			reasoning_effort: 'xhigh'
		});
	});

	it("falls back to the model's default for a Model defaults level it lacks", () => {
		const d = resolveBackendDescriptor();
		// `max` is Claude's word, not Qwen 3.8's: nothing is sent.
		expect(getChatTemplateKwargs(d)).toEqual({ enable_thinking: true });
		expect(reasoningInUse(d)).toBe('xhigh');
	});

	it('forgets a choice set back to Model defaults', () => {
		setLocalModelReasoning(QWEN38, { thinking: false, effort: null });
		expect(turnReasoning(resolveBackendDescriptor()).thinking).toBe(false);
		setLocalModelReasoning(QWEN38, { thinking: null, effort: null });
		expect(resolveBackendDescriptor().modelReasoning).toEqual({ thinking: null, effort: null });
	});
});

describe('an OpenRouter model reasons its own way', () => {
	const OR = 'https://openrouter.ai/api';
	const orCaps: RemoteReasoningCaps = {
		supported: true,
		default_enabled: true,
		toggle: 'effort',
		kwarg: null,
		effort_levels: ['none', 'low', 'medium', 'high'],
		default_effort: 'medium',
		mandatory: false
	};

	function useOpenRouter(model: string): void {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: OR,
			remoteModelId: model,
			remoteBackendKind: 'openrouter'
		});
	}

	it('takes its effort from the levels saved with it when no catalog is loaded', () => {
		recordFacts(OR, 'openai/gpt-6', { reasoningCaps: orCaps }, 'auto-probe');
		recordFacts(OR, 'openai/gpt-6', { thinking: true, effort: 'low' }, 'manual');
		useOpenRouter('openai/gpt-6');
		const d = resolveBackendDescriptor();
		expect(d.kind).toBe('openrouter');
		expect(d.reasoningMode).toEqual({ kind: 'openrouter-effort', effort: 'low', mandatory: false });
		expect(getOpenRouterReasoningParam(d)).toEqual({ effort: 'low' });
	});

	it('is told to stop only when it lists none, whatever its saved caps say', () => {
		const effort_levels = ['low', 'medium', 'high'];
		const off = (caps: RemoteReasoningCaps) => {
			const override = { baseUrl: OR, modelId: 'openai/gpt-6', discovered: { reasoning: caps } };
			return getOpenRouterReasoningParam(resolveBackendDescriptor(override), false);
		};
		expect(off(orCaps)).toEqual({ effort: 'none' });
		// A job saved before `mandatory` was kept.
		expect(off({ ...orCaps, effort_levels, mandatory: undefined })).toBeNull();
	});

	it('does the same for a job pointed at it', () => {
		recordFacts(OR, 'openai/gpt-6', { reasoningCaps: orCaps }, 'auto-probe');
		const d = resolveBackendDescriptor({ baseUrl: `${OR}/v1`, modelId: 'openai/gpt-6' });
		expect(d.reasoningSupported).toBe(true);
		expect(d.reasoningEffort?.levels).toEqual(orCaps.effort_levels);
	});

	it('offers Off for none, and no Off when it must reason', () => {
		expect(choiceOptions(orCaps.effort_levels ?? [], '').map((o) => o.value)).toEqual([
			'',
			'low',
			'medium',
			'high',
			'off'
		]);
		expect(choiceOptions(['low', 'high'], '', false).map((o) => o.value)).toEqual([
			'',
			'low',
			'high'
		]);
	});
});

describe('the default effort a Code session shows', () => {
	it('names the level a turn sends', () => {
		updateSettings({ reasoningEffort: 'low' });
		expect(defaultEffort(resolveBackendDescriptor())).toBe('low');
	});

	it("falls back to the model's own default for a level it lacks", () => {
		// `max` is not one of Qwen 3.8's levels, so nothing is sent.
		expect(defaultEffort(resolveBackendDescriptor())).toBe('xhigh');
	});

	it('names no Model defaults level for a model with no levels', () => {
		updateSettings({ reasoningEffort: 'medium' });
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://toolchest.test:3000',
			remoteModelId: 'mystery-model',
			remoteBackendKind: 'llama-toolchest'
		});
		const d = resolveBackendDescriptor();
		expect(d.reasoningEffort).toBeNull();
		expect(defaultEffort(d)).toBeNull();
	});
});
