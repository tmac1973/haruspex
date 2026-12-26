import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import {
	getSettings,
	updateInferenceBackend,
	updateSettings,
	getSamplingParams,
	getChatTemplateKwargs,
	getOpenRouterReasoningParam,
	reasoningInUse,
	setActiveLocalModel,
	SETTINGS_KEY,
	clampResponseTokens,
	chatTurnMaxIterations,
	DEFAULT_MAX_RESPONSE_TOKENS,
	DEFAULT_MAX_RESPONSE_TOKENS_FILE_WRITE,
	MIN_MAX_RESPONSE_TOKENS,
	MAX_MAX_RESPONSE_TOKENS,
	setMcpServers,
	hasEnabledMcpServer,
	startableMcpServers,
	getJobKeepAwake,
	type JobKeepAwake,
	type SamplingOptions
} from '#lib/stores/settings.ts';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import {
	__resetOpenRouterCatalogForTests,
	getOpenRouterCatalog,
	setOpenRouterCatalog
} from '#lib/stores/openrouterCatalog.svelte.ts';

/** The settings module as a fresh start loads it from `stored`; null is a new install. */
async function freshSettings(stored: Record<string, unknown> | null) {
	if (stored) localStorage.setItem(SETTINGS_KEY, JSON.stringify(stored));
	else localStorage.removeItem(SETTINGS_KEY);
	vi.resetModules();
	return import('#lib/stores/settings.ts');
}

// The sampling/template/reasoning readers now take a resolved backend
// descriptor instead of re-reading the settings mode themselves. These
// tests still drive configuration through the real settings store and
// resolve fresh — the resolver matrix itself is covered in
// #lib/inference/descriptor.test.ts.
const sampling = (opts?: SamplingOptions) => getSamplingParams(resolveBackendDescriptor(), opts);
const kwargs = (thinking?: boolean | null, effort?: string | null) =>
	getChatTemplateKwargs(resolveBackendDescriptor(), thinking, effort);
const reasoningParam = (thinking?: boolean | null, effort?: string | null) =>
	getOpenRouterReasoningParam(resolveBackendDescriptor(), thinking, effort);

describe('inference backend settings', () => {
	beforeEach(() => {
		// Reset to defaults for each test. We can't clear the module
		// state directly, so we flip settings back to sane values using
		// the public API.
		updateSettings({ contextSize: 32768 });
		updateInferenceBackend({
			mode: 'local',
			remoteBaseUrl: '',
			remoteApiKey: '',
			remoteModelId: '',
			remoteServers: [],
			remoteBackendKind: null
		});
	});

	it('defaults to local mode with no remote config', () => {
		const s = getSettings();
		expect(s.inferenceBackend.mode).toBe('local');
		expect(s.inferenceBackend.remoteBaseUrl).toBe('');
		expect(s.inferenceBackend.remoteModelId).toBe('');
		expect(s.inferenceBackend.remoteServers).toEqual([]);
		expect(s.inferenceBackend.remoteBackendKind).toBeNull();
	});

	it('updateInferenceBackend preserves unmentioned fields', () => {
		updateInferenceBackend({
			remoteBaseUrl: 'http://host:8080',
			remoteApiKey: 'secret',
			remoteModelId: 'qwen'
		});
		updateInferenceBackend({ allowParallelInference: true });
		const inf = getSettings().inferenceBackend;
		expect(inf.remoteBaseUrl).toBe('http://host:8080');
		expect(inf.remoteApiKey).toBe('secret');
		expect(inf.remoteModelId).toBe('qwen');
		expect(inf.allowParallelInference).toBe(true);
	});
});

describe('sampling profile resolution', () => {
	beforeEach(() => {
		updateInferenceBackend({
			mode: 'local',
			remoteBaseUrl: '',
			remoteApiKey: '',
			remoteModelId: '',
			remoteBackendKind: null
		});
		updateSettings({ thinkingEnabled: true });
		setActiveLocalModel('Qwen3.5-9B-Q4_K_M.gguf');
	});

	it('sends NO sampling overrides to an unrecognized local model', () => {
		setActiveLocalModel('Mystery-Model.gguf');
		updateSettings({ thinkingEnabled: false });
		expect(sampling()).toEqual({});
	});

	it('uses Gemma 4 sampling (top_k=64, no presence_penalty) for local Gemma 4', () => {
		setActiveLocalModel('gemma-4-12b-it-UD-Q6_K_XL.gguf');
		updateSettings({ thinkingEnabled: true });
		expect(sampling()).toEqual({ temperature: 1.0, top_p: 0.95, top_k: 64 });
	});

	it('sends NO sampling overrides to an unrecognized remote model', () => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://localhost:1234',
			remoteModelId: 'llama-3.3-70b-instruct',
			remoteBackendKind: null,
			remoteSampling: null
		});
		// All fields undefined → buildRequestBody omits them and the serving
		// backend's own defaults win (Qwen's presence_penalty 1.5 must NOT
		// leak to non-Qwen models).
		expect(sampling()).toEqual({});
		expect(sampling({ codeContext: true })).toEqual({});
	});

	it('still sends Qwen params to a recognized Qwen remote model', () => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://localhost:1234',
			remoteModelId: 'Qwen3.5-9B-Instruct',
			remoteBackendKind: null,
			remoteSampling: null
		});
		updateSettings({ thinkingEnabled: false });
		expect(sampling().presence_penalty).toBe(1.5);
		expect(sampling().top_k).toBe(20);
	});

	it('sends nothing but omitted top_k/min_p for an unrecognized OpenRouter model', () => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'https://openrouter.ai/api',
			remoteModelId: 'anthropic/claude-sonnet-5',
			remoteBackendKind: 'openrouter',
			remoteSampling: null
		});
		const p = sampling();
		expect(p.temperature).toBeUndefined();
		expect(p.top_p).toBeUndefined();
		expect(p.top_k).toBeUndefined();
		expect(p.min_p).toBeUndefined();
		expect(p.presence_penalty).toBeUndefined();
	});

	it('keeps temperature/top_p/presence for a Qwen model on OpenRouter, without top_k/min_p', () => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'https://openrouter.ai/api',
			remoteModelId: 'qwen/qwen3.5-9b-instruct',
			remoteBackendKind: 'openrouter',
			remoteSampling: null
		});
		updateSettings({ thinkingEnabled: false });
		const p = sampling();
		expect(p.temperature).toBe(0.7);
		expect(p.presence_penalty).toBe(1.5);
		expect(p.top_k).toBeUndefined();
		expect(p.min_p).toBeUndefined();
	});

	it('thinking mode + general task uses Qwen 3.5 thinking general profile', () => {
		updateSettings({ thinkingEnabled: true });
		expect(sampling()).toEqual({
			temperature: 1.0,
			top_p: 0.95,
			top_k: 20,
			min_p: 0.0,
			presence_penalty: 1.5
		});
	});

	it('thinking mode + code context uses Qwen 3.5 coding profile', () => {
		updateSettings({ thinkingEnabled: true });
		expect(sampling({ codeContext: true })).toEqual({
			temperature: 0.6,
			top_p: 0.95,
			top_k: 20,
			min_p: 0.0,
			presence_penalty: 0.0
		});
	});

	it('non-thinking mode + general task uses Qwen 3.5 non-thinking profile', () => {
		updateSettings({ thinkingEnabled: false });
		expect(sampling()).toEqual({
			temperature: 0.7,
			top_p: 0.8,
			top_k: 20,
			min_p: 0.0,
			presence_penalty: 1.5
		});
	});

	it('Qwen 3.6 35B-A3B (sparse) shares the qwen3.5 profile', () => {
		setActiveLocalModel('Qwen3.6-35B-A3B-UD-IQ4_NL.gguf');
		expect(resolveBackendDescriptor().samplingFamily).toBe('qwen3.5');
		updateSettings({ thinkingEnabled: true });
		expect(sampling().presence_penalty).toBe(1.5);
	});

	it('the dense 27B uses presence_penalty 0.0 for thinking/general', () => {
		setActiveLocalModel('Qwen3.8-27B-IQ4_NL.gguf');
		expect(resolveBackendDescriptor().samplingFamily).toBe('qwen-dense-27b');
		updateSettings({ thinkingEnabled: true });
		expect(sampling()).toEqual({
			temperature: 1.0,
			top_p: 0.95,
			top_k: 20,
			min_p: 0.0,
			presence_penalty: 0.0
		});
		// Non-thinking general still matches the rest of the lineup.
		updateSettings({ thinkingEnabled: false });
		expect(sampling().presence_penalty).toBe(1.5);
	});

	it('non-thinking mode + code context mirrors general (Qwen 3.5 has no published coding/non-thinking profile)', () => {
		updateSettings({ thinkingEnabled: false });
		expect(sampling({ codeContext: true })).toEqual(sampling());
	});

	it('clears active local model when set to null (default profile still applies)', () => {
		setActiveLocalModel(null);
		// No filename → local models still get the default Qwen profile.
		expect(resolveBackendDescriptor().samplingFamily).toBe('qwen3.5');
	});
});

describe('toolchest-discovered capabilities', () => {
	const samplingCaps = {
		default: { temperature: 1.0, top_p: 0.99, top_k: 99, presence_penalty: 9.0 },
		presets: [
			{ name: 'thinking', temperature: 0.6, top_p: 0.95, top_k: 20, presence_penalty: 0.5 },
			{ name: 'non-thinking', temperature: 0.7, top_p: 0.8, top_k: 20, presence_penalty: 1.5 },
			{ name: 'thinking-coding', temperature: 0.3, top_p: 0.9, top_k: 10, presence_penalty: 0.0 }
		]
	};

	beforeEach(() => {
		updateSettings({ thinkingEnabled: true });
		// Start each test from a clean non-toolchest remote so gating is off
		// until a test opts in.
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://localhost:1234',
			remoteModelId: 'qwen3.5',
			remoteBackendKind: null,
			remoteSampling: null,
			remoteReasoning: null
		});
	});

	it('uses the thinking preset for a toolchest backend', () => {
		updateInferenceBackend({ remoteBackendKind: 'llama-toolchest', remoteSampling: samplingCaps });
		expect(sampling()).toEqual({
			temperature: 0.6,
			top_p: 0.95,
			top_k: 20,
			min_p: 0.0,
			presence_penalty: 0.5
		});
	});

	it('uses the thinking-coding preset under code context', () => {
		updateInferenceBackend({ remoteBackendKind: 'llama-toolchest', remoteSampling: samplingCaps });
		expect(sampling({ codeContext: true })).toEqual({
			temperature: 0.3,
			top_p: 0.9,
			top_k: 10,
			min_p: 0.0,
			presence_penalty: 0.0
		});
	});

	it('uses the non-thinking preset when thinking is off', () => {
		updateSettings({ thinkingEnabled: false });
		updateInferenceBackend({ remoteBackendKind: 'llama-toolchest', remoteSampling: samplingCaps });
		expect(sampling().temperature).toBe(0.7);
	});

	it('falls back to the built-in profile for fields a preset omits', () => {
		updateInferenceBackend({
			remoteBackendKind: 'llama-toolchest',
			remoteSampling: { default: {}, presets: [{ name: 'thinking', temperature: 0.42 }] }
		});
		const p = sampling();
		expect(p.temperature).toBe(0.42); // from preset
		expect(p.top_k).toBe(20); // from built-in qwen3.5 thinking/general
		expect(p.presence_penalty).toBe(1.5); // from built-in
	});

	it('ignores discovered sampling for a non-toolchest backend', () => {
		// Same sampling blob, but backend kind isn't toolchest → built-ins win.
		updateInferenceBackend({ remoteBackendKind: 'openai-compat', remoteSampling: samplingCaps });
		expect(sampling().temperature).toBe(1.0); // Qwen 3.5 thinking/general
	});

	it('forwards the discovered reasoning kwarg', () => {
		updateInferenceBackend({
			remoteBackendKind: 'llama-toolchest',
			remoteReasoning: {
				supported: true,
				default_enabled: true,
				toggle: 'chat_template_kwargs',
				kwarg: 'enable_thinking'
			}
		});
		expect(kwargs()).toEqual({ enable_thinking: true });
		expect(resolveBackendDescriptor().reasoningSupported).toBe(true);
	});

	it('sends no template kwargs for a non-reasoning toolchest model', () => {
		updateInferenceBackend({
			remoteBackendKind: 'llama-toolchest',
			remoteReasoning: { supported: false, default_enabled: false, toggle: 'none', kwarg: null }
		});
		expect(kwargs()).toEqual({});
		expect(resolveBackendDescriptor().reasoningSupported).toBe(false);
	});

	it('keeps enable_thinking for a recognized Qwen remote regardless of discovery', () => {
		updateSettings({ thinkingEnabled: false });
		updateInferenceBackend({ remoteBackendKind: 'openai-compat', remoteReasoning: null });
		// beforeEach sets remoteModelId 'qwen3.5' — a recognized family.
		expect(kwargs()).toEqual({ enable_thinking: false });
		expect(resolveBackendDescriptor().reasoningSupported).toBe(true);
	});

	it('sends no template kwargs to an unrecognized remote model', () => {
		// enable_thinking is a Qwen chat-template kwarg — an unknown remote
		// model must not receive it (mirrors the sampling fallback rule),
		// and the Settings reasoning toggle hides since it would be a no-op.
		updateInferenceBackend({
			remoteModelId: 'llama-3.3-70b-instruct',
			remoteBackendKind: 'openai-compat',
			remoteReasoning: null
		});
		expect(kwargs()).toEqual({});
		expect(kwargs(true)).toEqual({});
		expect(resolveBackendDescriptor().reasoningSupported).toBe(false);
	});
});

/**
 * Per-job sampling source. The motivating case: an operator configures
 * sampling on their llama-toolchest server and does not want the client
 * sending its own values over the top. 'server' has to mean *nothing sent*,
 * not "nothing sent unless some other branch fills it in".
 */
describe('sampling source', () => {
	beforeEach(() => {
		updateSettings({ thinkingEnabled: true });
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://localhost:1234',
			remoteModelId: 'qwen3.5',
			remoteBackendKind: null,
			remoteSampling: null,
			remoteReasoning: null
		});
	});

	it("sends nothing under 'server', even for a fully-tuned family", () => {
		// The same descriptor under 'profile' produces a full parameter set;
		// 'server' must suppress every one of them.
		expect(sampling({ samplingSource: 'profile' })).not.toEqual({});
		expect(sampling({ samplingSource: 'server' })).toEqual({});
	});

	it("sends nothing under 'server' even when the server published presets", () => {
		updateInferenceBackend({
			remoteBackendKind: 'llama-toolchest',
			remoteSampling: { default: { temperature: 0.5 }, presets: [] }
		});
		// Echoing the server's own numbers back is harmless but pointless;
		// the contract is that this source touches nothing.
		expect(sampling({ samplingSource: 'server' })).toEqual({});
	});

	it("omitting the source keeps the historical 'profile' behavior", () => {
		expect(sampling()).toEqual(sampling({ samplingSource: 'profile' }));
	});

	it("sends exactly the given values under 'custom'", () => {
		expect(
			sampling({ samplingSource: 'custom', samplingParams: { temperature: 0.15, top_k: 5 } })
		).toEqual({ temperature: 0.15, top_k: 5 });
	});

	it("treats 'custom' with no params as sending nothing", () => {
		expect(sampling({ samplingSource: 'custom', samplingParams: null })).toEqual({});
	});

	it("does not let a family profile leak into 'custom' values", () => {
		// A blank field means "omit this parameter", so the tuned profile's
		// value for it must not be substituted.
		const out = sampling({ samplingSource: 'custom', samplingParams: { temperature: 0.15 } });
		expect(out.top_p).toBeUndefined();
		expect(out.presence_penalty).toBeUndefined();
	});

	it('still drops top_k/min_p for OpenRouter under custom values', () => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'https://openrouter.ai/api',
			remoteBackendKind: 'openrouter',
			remoteModelId: 'anthropic/claude-sonnet-5'
		});
		const out = sampling({
			samplingSource: 'custom',
			samplingParams: { temperature: 0.2, top_k: 40, min_p: 0.1, top_p: 0.9 }
		});
		// A hand-typed top_k must not 400 an overnight run on a stricter
		// upstream provider.
		expect(out).toEqual({ temperature: 0.2, top_p: 0.9, presence_penalty: undefined });
	});
});

describe('reasoning override (Code tab per-tab toggle)', () => {
	beforeEach(() => {
		updateInferenceBackend({
			mode: 'local',
			remoteBackendKind: null,
			remoteSampling: null,
			remoteReasoning: null
		});
		setActiveLocalModel('Qwen3.5-9B-Q4_K_M.gguf');
		updateSettings({ thinkingEnabled: true });
	});

	it('forces thinking off regardless of the global setting', () => {
		expect(kwargs(false)).toEqual({ enable_thinking: false });
		// Non-thinking general profile (temp 0.7) despite the global setting being on.
		expect(sampling({ thinkingEnabled: false }).temperature).toBe(0.7);
	});

	it('forces thinking on when the global setting is off', () => {
		updateSettings({ thinkingEnabled: false });
		expect(kwargs(true)).toEqual({ enable_thinking: true });
		expect(sampling({ thinkingEnabled: true }).temperature).toBe(1.0);
	});

	it('falls back to the global setting when the override is null/undefined', () => {
		expect(kwargs()).toEqual({ enable_thinking: true });
		expect(kwargs(null)).toEqual({ enable_thinking: true });
		expect(sampling({}).temperature).toBe(1.0);
	});
});

/**
 * The rule this suite exists for: a level that the active model does not
 * advertise must never reach the wire. Qwen 3.8's template calls
 * `raise_exception` on an unknown value, so a stale selection left over from a
 * different model would 500 the whole turn rather than degrade to a default.
 */
describe('reasoning effort', () => {
	beforeEach(() => {
		updateInferenceBackend({
			mode: 'local',
			remoteBackendKind: null,
			remoteSampling: null,
			remoteReasoning: null
		});
		setActiveLocalModel('Qwen3.8-27B-IQ4_NL.gguf');
		updateSettings({ thinkingEnabled: true, reasoningEffort: null });
	});

	// The levels a server reported would reach the other suites.
	afterEach(() => updateInferenceBackend({ mode: 'local', remoteReasoning: null }));

	it('sends effort alongside the thinking kwarg, in one object', () => {
		updateSettings({ reasoningEffort: 'medium' });
		expect(kwargs()).toEqual({ enable_thinking: true, reasoning_effort: 'medium' });
	});

	it('sends no effort key at all when none is selected', () => {
		// The default: the template applies its own xhigh, exactly as before
		// this control existed. An upgrade must not change any job's behavior.
		expect(kwargs()).toEqual({ enable_thinking: true });
	});

	it('drops a level the active model does not advertise', () => {
		updateSettings({ reasoningEffort: 'high' }); // an OpenRouter level
		expect(kwargs()).toEqual({ enable_thinking: true });
	});

	it('omits effort while reasoning is off — there is no block to shape', () => {
		updateSettings({ reasoningEffort: 'low' });
		expect(kwargs(false)).toEqual({ enable_thinking: false });
		updateSettings({ thinkingEnabled: false });
		expect(kwargs()).toEqual({ enable_thinking: false });
	});

	it('sends the level none with reasoning off, for a model that lists it', () => {
		// Hy4.1's template ignores enable_thinking and stops only at `none`.
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://toolchest:3000',
			remoteModelId: 'hy4.1-flash',
			remoteBackendKind: 'llama-toolchest',
			remoteReasoning: {
				supported: true,
				default_enabled: true,
				toggle: 'chat_template_kwargs',
				kwarg: 'enable_thinking',
				effort_levels: ['none', 'minimal', 'high']
			}
		});
		updateSettings({ reasoningEffort: 'high' });
		expect(kwargs(false)).toEqual({ enable_thinking: false, reasoning_effort: 'none' });
		expect(kwargs(true)).toEqual({ enable_thinking: true, reasoning_effort: 'high' });
	});

	it('drives a template that has only levels, at its lowest with reasoning off', () => {
		// gpt-oss: levels, and no switch.
		const useLevels = (effort_levels: string[]) =>
			updateInferenceBackend({
				mode: 'remote',
				remoteBaseUrl: 'http://toolchest:3000',
				remoteModelId: 'gpt-oss-20b',
				remoteBackendKind: 'llama-toolchest',
				remoteReasoning: {
					supported: true,
					default_enabled: true,
					toggle: 'reasoning_effort',
					kwarg: null,
					effort_levels
				}
			});
		useLevels(['low', 'medium', 'high']);
		updateSettings({ reasoningEffort: 'high' });
		expect(kwargs(true)).toEqual({ reasoning_effort: 'high' });
		expect(kwargs(false)).toEqual({ reasoning_effort: 'low' });
		expect(reasoningInUse(resolveBackendDescriptor())).toBe('high');
		updateSettings({ thinkingEnabled: false });
		expect(reasoningInUse(resolveBackendDescriptor())).toBe('low');
		useLevels(['none', 'low', 'high']);
		expect(kwargs(false)).toEqual({ reasoning_effort: 'none' });
		expect(reasoningInUse(resolveBackendDescriptor())).toBe('off');
		useLevels([]);
		expect(kwargs(true)).toEqual({});
		expect(kwargs(false)).toEqual({});
	});

	it('lets a per-turn override outrank the global selection', () => {
		updateSettings({ reasoningEffort: 'xhigh' });
		expect(kwargs(null, 'low')).toEqual({ enable_thinking: true, reasoning_effort: 'low' });
		// An unusable override falls through to "send nothing", not to the
		// global value — the override is a statement about this turn.
		expect(kwargs(null, 'bogus')).toEqual({ enable_thinking: true });
	});

	it('sends nothing for a model with no effort axis', () => {
		setActiveLocalModel('Qwen3.5-9B-IQ4_NL.gguf');
		updateSettings({ reasoningEffort: 'medium' });
		expect(kwargs()).toEqual({ enable_thinking: true });
	});
});

describe('OpenRouter backend', () => {
	beforeEach(() => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'https://openrouter.ai/api',
			remoteApiKey: 'sk-or-test',
			remoteModelId: 'openai/o3',
			remoteBackendKind: 'openrouter',
			openrouterKeyStatus: null,
			openrouterKeyStatusAt: null,
			openrouterReasoningEffort: null
		});
		setOpenRouterCatalog([
			{
				id: 'openai/o3',
				name: 'o3',
				context_length: 200000,
				architecture: { input_modalities: ['text'], output_modalities: ['text'] },
				supported_parameters: ['tools', 'reasoning'],
				pricing: { prompt: '0.001', completion: '0.003', request: '0' },
				reasoning: {
					// Every model that may stop lists `none`, as the real catalog does.
					supported_efforts: ['high', 'medium', 'low', 'none'],
					default_effort: 'medium',
					default_enabled: true,
					mandatory: false
				},
				expiration_date: null
			},
			{
				id: 'openai/gpt-4o',
				name: 'GPT-4o',
				context_length: 128000,
				architecture: { input_modalities: ['text', 'image'], output_modalities: ['text'] },
				supported_parameters: ['tools', 'temperature'],
				pricing: { prompt: '0.00001', completion: '0.00003', request: '0' },
				expiration_date: null
			}
		]);
		updateSettings({ thinkingEnabled: true, reasoningEffort: 'high' });
	});

	afterEach(__resetOpenRouterCatalogForTests);

	it('omits ALL sampling params for a non-Qwen OpenRouter model', () => {
		// The fixture's model is openai/o3 — not a recognized family, so no
		// sampling overrides at all: undefined fields are omitted from the
		// request and OpenRouter/provider defaults win. (The Qwen-on-
		// OpenRouter passthrough is covered in the sampling-profile suite.)
		expect(sampling()).toEqual({
			temperature: undefined,
			top_p: undefined,
			presence_penalty: undefined
		});
	});

	it('returns empty chat_template_kwargs for OpenRouter', () => {
		expect(kwargs()).toEqual({});
		expect(kwargs(true)).toEqual({});
	});

	it('reports reasoning supported when the OpenRouter model has reasoning caps', () => {
		expect(resolveBackendDescriptor().reasoningSupported).toBe(true);
	});

	it('returns the configured reasoning effort', () => {
		expect(reasoningParam()).toEqual({ effort: 'high' });
	});

	it('returns effort none when thinking is disabled and the model is not mandatory', () => {
		updateSettings({ thinkingEnabled: false });
		expect(reasoningParam()).toEqual({ effort: 'none' });
	});

	it('returns the default effort when thinking is disabled for a mandatory model', () => {
		// Make the model mandatory.
		const catalog = getOpenRouterCatalog() ?? [];
		catalog[0].reasoning!.mandatory = true;
		setOpenRouterCatalog(catalog);
		updateSettings({ thinkingEnabled: false });
		expect(reasoningParam()).toEqual({ effort: 'high' });
	});

	it('returns null when the selected model is not reasoning-capable', () => {
		updateInferenceBackend({ remoteModelId: 'openai/gpt-4o' });
		expect(reasoningParam()).toBeNull();
	});

	it('returns null for non-OpenRouter backends', () => {
		updateInferenceBackend({ mode: 'local', remoteBackendKind: null });
		expect(reasoningParam()).toBeNull();
	});

	it('falls back to the catalog default rather than omitting the param', () => {
		// Deliberately asymmetric with getChatTemplateKwargs, which omits the
		// kwarg entirely when nothing is selected. Each preserves what its
		// backend did before the shared selector existed.
		updateSettings({ reasoningEffort: null });
		expect(reasoningParam()).toEqual({ effort: 'medium' });
		// Same for a level this model doesn't publish.
		updateSettings({ reasoningEffort: 'xhigh' });
		expect(reasoningParam()).toEqual({ effort: 'medium' });
	});

	it('lets a per-turn override pick a published level', () => {
		expect(reasoningParam(null, 'low')).toEqual({ effort: 'low' });
	});
});

describe('load-time reasoning-effort default', () => {
	// Same fresh-module idiom as the suite below: load() only runs at module
	// init, so each case primes localStorage and re-imports.
	let priorRaw: string | null;

	beforeEach(() => {
		priorRaw = localStorage.getItem(SETTINGS_KEY);
	});

	afterEach(() => {
		if (priorRaw === null) {
			localStorage.removeItem(SETTINGS_KEY);
		} else {
			localStorage.setItem(SETTINGS_KEY, priorRaw);
		}
		vi.resetModules();
	});

	const loadWith = async (stored: Record<string, unknown>) =>
		(await freshSettings(stored)).getSettings();

	it('ships medium, so Qwen 3.8 does not think at its own xhigh default', async () => {
		localStorage.removeItem(SETTINGS_KEY);
		vi.resetModules();
		const fresh = await import('#lib/stores/settings.ts');
		expect(fresh.getSettings().reasoningEffort).toBe('medium');
	});

	it('keeps an ffmpeg path set before there was a choice of ffmpeg', async () => {
		expect((await loadWith({})).videoFfmpegChoice).toBe('auto');
		expect((await loadWith({ videoFfmpegPath: '/opt/ffmpeg' })).videoFfmpegChoice).toBe('custom');
		expect(
			(await loadWith({ videoFfmpegPath: '/opt/ffmpeg', videoFfmpegChoice: 'bundled' }))
				.videoFfmpegChoice
		).toBe('bundled');
		expect((await loadWith({ videoFfmpegChoice: 'nonsense' })).videoFfmpegChoice).toBe('auto');
		expect((await loadWith({})).videoMeltChoice).toBe('auto');
		expect((await loadWith({ videoMeltPath: '/opt/melt' })).videoMeltChoice).toBe('custom');
		expect(
			(await loadWith({ videoMeltPath: '/opt/melt', videoMeltChoice: 'auto' })).videoMeltChoice
		).toBe('auto');
		expect((await loadWith({})).videoEditor).toBe('shotcut');
		expect((await loadWith({ videoEditor: 'kdenlive' })).videoEditor).toBe('kdenlive');
	});

	it('turns repo trust stored as true/false into records', async () => {
		const s = await loadWith({
			skills: {
				trustedRepos: { '/a': true, '/b': false, '/c': { trusted: true, origin: null, skills: [] } }
			}
		});
		expect(s.skills.trustedRepos).toEqual({
			'/a': { trusted: true },
			'/b': { trusted: false },
			'/c': { trusted: true, origin: null, skills: [] }
		});
		expect(s.skills.autonomous).toBe('auto');
	});

	it('adopts medium for an install that predates the flag and chose nothing', async () => {
		const s = await loadWith({ reasoningEffort: null });
		expect(s.reasoningEffort).toBe('medium');
	});

	it('leaves a level the user actually picked alone', async () => {
		const s = await loadWith({ reasoningEffort: 'xhigh' });
		expect(s.reasoningEffort).toBe('xhigh');
	});

	it('honours Model default once the migration has run', async () => {
		// The ambiguity this flag exists to resolve: the same stored `null` as
		// the second case, but chosen deliberately after the default shipped.
		const s = await loadWith({ reasoningEffort: null, reasoningEffortDefaulted: true });
		expect(s.reasoningEffort).toBeNull();
	});

	it('still migrates the legacy OpenRouter-only level forward', async () => {
		const s = await loadWith({
			inferenceBackend: { openrouterReasoningEffort: 'high' }
		});
		expect(s.reasoningEffort).toBe('high');
	});

	it('marks the install so the migration cannot run twice', async () => {
		const s = await loadWith({ reasoningEffort: null });
		expect(s.reasoningEffortDefaulted).toBe(true);
	});
});

/**
 * A real project's files did not fit in the old 32768 ceiling: a planning run
 * burned three attempts and ~13 minutes on a 31,000-character phase file, and
 * surfaced it as "requires non-empty content" — which a user has no way to
 * connect to a number in Settings → Inference. Raising the default only helps if
 * existing installs move too.
 */
describe('load-time file-write ceiling migration', () => {
	// The store is a module singleton, so exercising load() needs a fresh
	// instance: prime localStorage, then re-import.
	const loadWith = async (stored: Record<string, unknown>) =>
		(await freshSettings(stored)).getSettings();

	it('raises an install still sitting on the old default', async () => {
		const s = await loadWith({ maxResponseTokensFileWrite: 32768 });
		expect(s.maxResponseTokensFileWrite).toBe(65536);
	});

	it('leaves a ceiling the user actually chose alone', async () => {
		const s = await loadWith({ maxResponseTokensFileWrite: 16384 });
		expect(s.maxResponseTokensFileWrite).toBe(16384);
	});

	it('honours 32768 once the migration has run', async () => {
		// The ambiguity the flag exists to resolve: the same stored number as
		// the first case, but chosen deliberately after the raise shipped.
		const s = await loadWith({
			maxResponseTokensFileWrite: 32768,
			maxResponseTokensFileWriteDefaulted: true
		});
		expect(s.maxResponseTokensFileWrite).toBe(32768);
	});

	it('marks the install so the migration cannot run twice', async () => {
		const s = await loadWith({ maxResponseTokensFileWrite: 32768 });
		expect(s.maxResponseTokensFileWriteDefaulted).toBe(true);
	});
});

describe('load-time context size floor', () => {
	const loadWith = async (stored: Record<string, unknown>) =>
		(await freshSettings(stored)).getSettings();

	it('raises a saved 8K or 16K to 32K', async () => {
		expect((await loadWith({ contextSize: 8192 })).contextSize).toBe(32768);
		expect((await loadWith({ contextSize: 16384 })).contextSize).toBe(32768);
	});

	it('leaves 32K and above alone', async () => {
		expect((await loadWith({ contextSize: 65536 })).contextSize).toBe(65536);
	});
});

describe('load-time Chat / Code / Shell split', () => {
	const loadWith = async (stored: Record<string, unknown>) =>
		(await freshSettings(stored)).getSettings();

	it('copies the shared system prompt into Code once', async () => {
		const s = await loadWith({ customSystemPrompt: 'Be brief.' });
		expect(s.customSystemPrompt).toBe('Be brief.');
		expect(s.codeCustomSystemPrompt).toBe('Be brief.');
	});

	it('keeps a Code prompt already set apart', async () => {
		const s = await loadWith({ customSystemPrompt: 'Be brief.', codeCustomSystemPrompt: '' });
		expect(s.codeCustomSystemPrompt).toBe('');
	});

	it('migrates legacy step limits cleanly on first load and preserves user overrides', async () => {
		// Untouched legacy defaults -> Code/Shell off, Chat on at 15, Notebooks on at 25.
		const untouched = await loadWith({
			codeMaxIterations: 40,
			shellMaxIterations: 40,
			chatMaxIterations: 10
		});
		expect(untouched.codeMaxIterations).toBe(40);
		expect(untouched.codeMaxIterationsEnabled).toBe(false);
		expect(untouched.shellMaxIterations).toBe(40);
		expect(untouched.shellMaxIterationsEnabled).toBe(false);
		expect(untouched.chatMaxIterations).toBe(15);
		expect(untouched.chatMaxIterationsEnabled).toBe(true);
		expect(untouched.notebooks.chatMaxIterations).toBe(25);
		expect(untouched.notebooks.chatMaxIterationsEnabled).toBe(true);
		expect(untouched.stepLimitsMigrated).toBe(true);

		// Customized values stay enabled and clamped (and Shell seeds from Code when unset).
		const customSeed = await loadWith({ codeMaxIterations: 80 });
		expect(customSeed.codeMaxIterations).toBe(80);
		expect(customSeed.codeMaxIterationsEnabled).toBe(true);
		expect(customSeed.shellMaxIterations).toBe(80);
		expect(customSeed.shellMaxIterationsEnabled).toBe(true);

		const customAll = await loadWith({
			codeMaxIterations: 80,
			shellMaxIterations: 20,
			chatMaxIterations: 30,
			notebooks: { semanticSearch: false, chatMaxIterations: 9999 }
		});
		expect(customAll.codeMaxIterations).toBe(80);
		expect(customAll.codeMaxIterationsEnabled).toBe(true);
		expect(customAll.shellMaxIterations).toBe(20);
		expect(customAll.shellMaxIterationsEnabled).toBe(true);
		expect(customAll.chatMaxIterations).toBe(30);
		expect(customAll.chatMaxIterationsEnabled).toBe(true);
		expect(customAll.notebooks.chatMaxIterations).toBe(500);

		// Post-migration intentional picks of legacy numbers are preserved verbatim.
		const postMigrated = await loadWith({
			stepLimitsMigrated: true,
			codeMaxIterations: 40,
			codeMaxIterationsEnabled: true,
			shellMaxIterations: 40,
			shellMaxIterationsEnabled: true,
			chatMaxIterations: 10,
			chatMaxIterationsEnabled: true
		});
		expect(postMigrated.codeMaxIterationsEnabled).toBe(true);
		expect(postMigrated.codeMaxIterations).toBe(40);
		expect(postMigrated.shellMaxIterationsEnabled).toBe(true);
		expect(postMigrated.chatMaxIterations).toBe(10);
	});
});

describe('load-time generationServers seeding', () => {
	let priorRaw: string | null;

	beforeEach(() => {
		priorRaw = localStorage.getItem(SETTINGS_KEY);
	});

	afterEach(() => {
		if (priorRaw === null) {
			localStorage.removeItem(SETTINGS_KEY);
		} else {
			localStorage.setItem(SETTINGS_KEY, priorRaw);
		}
		vi.resetModules();
	});

	const loadWith = async (stored: Record<string, unknown>) =>
		(await freshSettings(stored)).getSettings().generationServers;

	it('saves every address the generation settings hold, once each', async () => {
		const servers = await loadWith({
			imageBackendBaseUrl: 'http://comfy:8188/',
			imageToolchestBaseUrl: 'http://box:3000',
			imageToolchestApiKeyId: 'k1',
			musicToolchestBaseUrl: ' http://box:3000 ',
			musicToolchestApiKeyId: 'k1',
			videoGenToolchestBaseUrl: 'http://other:3000',
			musicAceBaseUrl: 'http://ace:8083'
		});
		expect(servers).toEqual([
			{ kind: 'comfyui', url: 'http://comfy:8188', keyId: null },
			{ kind: 'llama-toolchest', url: 'http://box:3000', keyId: 'k1' },
			{ kind: 'llama-toolchest', url: 'http://other:3000', keyId: null },
			{ kind: 'ace-server', url: 'http://ace:8083', keyId: null }
		]);
	});

	it('keeps a saved list as it is, even an emptied one', async () => {
		const servers = await loadWith({
			imageToolchestBaseUrl: 'http://box:3000',
			generationServers: []
		});
		expect(servers).toEqual([]);
	});
});

describe('legacy OpenRouter catalog', () => {
	const model = {
		id: 'openai/o3',
		name: 'o3',
		context_length: 200000,
		architecture: { input_modalities: ['text'], output_modalities: ['text'] },
		supported_parameters: ['tools'],
		pricing: { prompt: '0', completion: '0', request: '0' },
		expiration_date: null
	};
	let priorRaw: string | null;

	beforeEach(() => {
		priorRaw = localStorage.getItem(SETTINGS_KEY);
		__resetOpenRouterCatalogForTests();
	});

	afterEach(() => {
		if (priorRaw === null) {
			localStorage.removeItem(SETTINGS_KEY);
		} else {
			localStorage.setItem(SETTINGS_KEY, priorRaw);
		}
		__resetOpenRouterCatalogForTests();
		vi.resetModules();
	});

	async function loadWith(inferenceBackend: Record<string, unknown>) {
		localStorage.setItem(SETTINGS_KEY, JSON.stringify({ inferenceBackend }));
		vi.resetModules();
		const settings = await import('#lib/stores/settings.ts');
		const catalog = await import('#lib/stores/openrouterCatalog.svelte.ts');
		return { settings, catalog };
	}

	it('moves a catalog saved in settings to its own store', async () => {
		const at = Date.now();
		const { settings, catalog } = await loadWith({
			openrouterCatalog: [model],
			openrouterCatalogAt: at
		});
		expect(catalog.getOpenRouterCatalog()).toEqual([model]);
		expect(catalog.isOpenRouterCatalogStale(at)).toBe(false);
		expect(settings.getSettings().inferenceBackend).not.toHaveProperty('openrouterCatalog');
		expect(settings.getSettings().inferenceBackend).not.toHaveProperty('openrouterCatalogAt');
	});

	it('keeps a newer catalog the store already has', async () => {
		setOpenRouterCatalog([{ ...model, id: 'newer' }]);
		const { catalog } = await loadWith({ openrouterCatalog: [model], openrouterCatalogAt: 1 });
		expect(catalog.getOpenRouterCatalog()?.[0].id).toBe('newer');
	});
});

describe('response token ceilings', () => {
	let priorRaw: string | null;

	beforeEach(() => {
		priorRaw = localStorage.getItem(SETTINGS_KEY);
	});

	afterEach(() => {
		if (priorRaw === null) {
			localStorage.removeItem(SETTINGS_KEY);
		} else {
			localStorage.setItem(SETTINGS_KEY, priorRaw);
		}
		vi.resetModules();
	});

	it('defaults to the normal and file-write response caps', () => {
		const s = getSettings();
		expect(s.maxResponseTokens).toBe(DEFAULT_MAX_RESPONSE_TOKENS);
		expect(s.maxResponseTokensFileWrite).toBe(DEFAULT_MAX_RESPONSE_TOKENS_FILE_WRITE);
		// A file write needs more room than a reply: a plan or source file
		// that did not fit surfaced as "requires non-empty content".
		expect(DEFAULT_MAX_RESPONSE_TOKENS_FILE_WRITE).toBeGreaterThan(DEFAULT_MAX_RESPONSE_TOKENS);
	});

	// The migration-safety check. An existing install's persisted blob predates
	// both fields; if the store's load-time merge applies defaults, no versioned
	// migration is needed. This test is what decides that.
	it('applies defaults to a settings blob saved before these fields existed', async () => {
		localStorage.setItem(SETTINGS_KEY, JSON.stringify({ contextSize: 65536, braveApiKey: 'kept' }));
		vi.resetModules();
		const fresh = await import('#lib/stores/settings.ts');
		const s = fresh.getSettings();
		expect(s.maxResponseTokens).toBe(DEFAULT_MAX_RESPONSE_TOKENS);
		expect(s.maxResponseTokensFileWrite).toBe(DEFAULT_MAX_RESPONSE_TOKENS_FILE_WRITE);
		// And nothing else was lost in the process.
		expect(s.contextSize).toBe(65536);
		expect(s.braveApiKey).toBe('kept');
	});

	it('clamps out-of-range values to the nearest bound', () => {
		expect(clampResponseTokens(0)).toBe(MIN_MAX_RESPONSE_TOKENS);
		expect(clampResponseTokens(-1)).toBe(MIN_MAX_RESPONSE_TOKENS);
		expect(clampResponseTokens(999999)).toBe(MAX_MAX_RESPONSE_TOKENS);
	});

	it('leaves an in-range value untouched', () => {
		expect(clampResponseTokens(16384)).toBe(16384);
	});

	it('falls back to the base default for a non-numeric entry', () => {
		expect(clampResponseTokens(Number.NaN)).toBe(DEFAULT_MAX_RESPONSE_TOKENS);
	});
});

describe('include images setting', () => {
	let prior: Pick<ReturnType<typeof getSettings>, 'includeImages' | 'imageModels'>;

	beforeEach(() => {
		localStorage.clear();
		const { includeImages, imageModels } = getSettings();
		prior = { includeImages, imageModels };
	});

	afterEach(() => {
		updateSettings(prior);
	});

	it('is on by default', () => {
		expect(getSettings().includeImages).toBe(true);
	});

	// A drawn picture of an animal is still "about something visual", so
	// without this line the model goes looking for photos to add to it.
});

describe('MCP servers', () => {
	const server = (over: Partial<McpServerConfig> = {}): McpServerConfig => ({
		id: 'srv-1',
		label: 'GitHub',
		enabled: true,
		source: { kind: 'catalog', entryId: 'github' },
		secrets: {},
		toolEnabled: {},
		proxyUse: 'auto',
		setupComplete: true,
		addonProjects: [],
		access: { chat: true, code: true, shell: false },
		...over
	});

	beforeEach(() => {
		setMcpServers([]);
	});

	it('starts with no servers', () => {
		expect(getSettings().integrations.mcp.servers).toEqual([]);
		expect(hasEnabledMcpServer()).toBe(false);
	});

	it('round-trips a server through the store', () => {
		const one = server({ secrets: { token: 'ghp_x' } });
		setMcpServers([one]);
		expect(getSettings().integrations.mcp.servers).toEqual([one]);
		expect(hasEnabledMcpServer()).toBe(true);
	});

	it('does not treat a server whose setup was abandoned as active', () => {
		// This is the difference from the email predicate. A server can be
		// enabled and still missing the credential its guided setup collects,
		// in which case starting it fails at spawn on something the user was
		// never asked for.
		setMcpServers([server({ setupComplete: false })]);
		expect(hasEnabledMcpServer()).toBe(false);
		expect(startableMcpServers()).toEqual([]);
	});

	it('does not treat a disabled server as active', () => {
		setMcpServers([server({ enabled: false })]);
		expect(hasEnabledMcpServer()).toBe(false);
	});

	it('reports only the startable servers, in settings order', () => {
		setMcpServers([
			server({ id: 'a', enabled: false }),
			server({ id: 'b' }),
			server({ id: 'c', setupComplete: false }),
			server({ id: 'd' })
		]);
		expect(startableMcpServers().map((s) => s.id)).toEqual(['b', 'd']);
	});

	it('leaves the other integrations alone when servers change', () => {
		const before = getSettings().integrations.email;
		setMcpServers([server()]);
		expect(getSettings().integrations.email).toEqual(before);
	});

	it('migrates legacy and partial MCP server records to default surface access', async () => {
		const legacy = {
			id: 'legacy-1',
			label: 'GitHub',
			enabled: true,
			source: { kind: 'catalog', entryId: 'github' },
			secrets: {},
			toolEnabled: {},
			proxyUse: 'auto',
			setupComplete: true
		};
		const partial = {
			...legacy,
			id: 'partial-1',
			access: { shell: true }
		};
		localStorage.setItem(
			SETTINGS_KEY,
			JSON.stringify({ integrations: { mcp: { servers: [legacy, partial] } } })
		);
		vi.resetModules();
		const fresh = await import('#lib/stores/settings.ts');
		const loaded = fresh.getSettings().integrations.mcp.servers;
		expect(loaded[0].access).toEqual({ chat: true, code: true, shell: false });
		expect(loaded[1].access).toEqual({ chat: true, code: true, shell: true });
	});
});

/**
 * Image generation is off until Settings → Image generation has a model: nothing is
 * resolved, started or downloaded for an install that never opted in.
 */
describe('image model settings', () => {
	it('default to no model', () => {
		expect(getSettings().imageModels).toEqual([]);
	});

	it('drop the old single-backend fields once asked, and write nothing when there are none', async () => {
		localStorage.setItem(
			SETTINGS_KEY,
			JSON.stringify({ imageBackendKind: 'comfyui', imageBackendApiKey: 'k', theme: 'dark' })
		);
		vi.resetModules();
		const fresh = await import('#lib/stores/settings.ts');
		fresh.forgetLegacyImageFields();
		const stored = JSON.parse(localStorage.getItem(SETTINGS_KEY)!);
		expect(stored).not.toHaveProperty('imageBackendKind');
		expect(stored).not.toHaveProperty('imageBackendApiKey');
		expect(stored.theme).toBe('dark');
		expect(stored.imageModels).toMatchObject([{ id: 'legacy', backend: 'comfyui' }]);
		localStorage.setItem(SETTINGS_KEY, 'untouched');
		fresh.forgetLegacyImageFields();
		expect(localStorage.getItem(SETTINGS_KEY)).toBe('untouched');
		localStorage.removeItem(SETTINGS_KEY);
		vi.resetModules();
	});
});

describe('load-time imageModels seeding', () => {
	let priorRaw: string | null;

	beforeEach(() => {
		priorRaw = localStorage.getItem(SETTINGS_KEY);
	});

	afterEach(() => {
		if (priorRaw === null) {
			localStorage.removeItem(SETTINGS_KEY);
		} else {
			localStorage.setItem(SETTINGS_KEY, priorRaw);
		}
		vi.resetModules();
	});

	const loadWith = async (stored: Record<string, unknown>) =>
		(await freshSettings(stored)).getSettings().imageModels;

	it('makes the chosen backend the first entry, and None no entry', async () => {
		expect(
			await loadWith({ imageBackendKind: 'lemonade', imageLemonadeBaseUrl: 'http://l:13305' })
		).toMatchObject([{ id: 'legacy', backend: 'lemonade', url: 'http://l:13305', caps: null }]);
		expect(await loadWith({ imageBackendKind: 'none' })).toEqual([]);
		expect(await loadWith({})).toEqual([]);
	});

	it('keeps a saved list as it is', async () => {
		const saved = [{ id: 'x', backend: 'local', model: 'ming' }];
		expect(await loadWith({ imageBackendKind: 'comfyui', imageModels: saved })).toEqual(saved);
	});
});

describe('load-time video model list', () => {
	let priorRaw: string | null;

	beforeEach(() => {
		priorRaw = localStorage.getItem(SETTINGS_KEY);
	});

	afterEach(() => {
		if (priorRaw === null) {
			localStorage.removeItem(SETTINGS_KEY);
		} else {
			localStorage.setItem(SETTINGS_KEY, priorRaw);
		}
		vi.resetModules();
	});

	const loadWith = async (stored: Record<string, unknown>) =>
		(await freshSettings(stored)).getSettings().videoModels;

	it('makes the old toolchest instance the first entry, and None no entry', async () => {
		expect(
			await loadWith({
				videoGenBackendKind: 'llama-toolchest',
				videoGenToolchestBaseUrl: 'http://box:3000',
				videoGenToolchestApiKeyId: 'k1',
				videoGenToolchestModelId: 'ltx-2.3'
			})
		).toMatchObject([
			{
				id: 'legacy',
				name: 'ltx-2.3',
				backend: 'llama-toolchest',
				url: 'http://box:3000',
				keyId: 'k1',
				model: 'ltx-2.3',
				caps: null
			}
		]);
		expect(await loadWith({ videoGenBackendKind: 'none' })).toEqual([]);
		expect(await loadWith({})).toEqual([]);
	});

	it('drops the old fields once the list is seeded', async () => {
		localStorage.setItem(
			SETTINGS_KEY,
			JSON.stringify({ videoGenBackendKind: 'llama-toolchest', videoGenToolchestModelId: 'x' })
		);
		vi.resetModules();
		const fresh = await import('#lib/stores/settings.ts');
		expect(fresh.getSettings()).not.toHaveProperty('videoGenBackendKind');
		expect(fresh.getSettings()).not.toHaveProperty('videoGenToolchestModelId');
	});

	it('keeps a saved list as it is, even an empty one', async () => {
		const saved = [{ id: 'x', backend: 'comfyui', model: 'wan.safetensors' }];
		expect(await loadWith({ videoGenBackendKind: 'llama-toolchest', videoModels: saved })).toEqual(
			saved
		);
		expect(await loadWith({ videoGenBackendKind: 'llama-toolchest', videoModels: [] })).toEqual([]);
	});
});

describe('load-time removed specialists', () => {
	let priorRaw: string | null;

	beforeEach(() => {
		priorRaw = localStorage.getItem(SETTINGS_KEY);
	});

	afterEach(() => {
		if (priorRaw === null) {
			localStorage.removeItem(SETTINGS_KEY);
		} else {
			localStorage.setItem(SETTINGS_KEY, priorRaw);
		}
		vi.resetModules();
	});

	it('drops a stored specialists list', async () => {
		const saved = [{ id: 'x', name: 'GLB', kind: 'glb', url: 'http://a:3000', model: 'm' }];
		localStorage.setItem(SETTINGS_KEY, JSON.stringify({ specialists: saved }));
		vi.resetModules();
		const fresh = await import('#lib/stores/settings.ts');
		expect('specialists' in fresh.getSettings()).toBe(false);
	});
});

/**
 * One proxy used to cover everything, though it was meant for search. The
 * split moves an existing proxy to the search side and leaves the network
 * proxy off, once.
 */
describe('load-time proxy split', () => {
	let priorRaw: string | null;

	beforeEach(() => {
		priorRaw = localStorage.getItem(SETTINGS_KEY);
	});

	afterEach(() => {
		if (priorRaw === null) localStorage.removeItem(SETTINGS_KEY);
		else localStorage.setItem(SETTINGS_KEY, priorRaw);
		vi.resetModules();
	});

	const loadWith = async (stored: Record<string, unknown>) => freshSettings(stored);

	const manual = { mode: 'manual', url: 'http://vpn:3128', bypass: 'example.com' };

	it('moves a pre-split proxy to search and turns the network proxy off', async () => {
		const m = await loadWith({ proxy: manual });
		const s = m.getSettings();
		expect(s.searchProxy).toEqual(manual);
		expect(s.proxy).toEqual({ ...manual, mode: 'none' });
		expect(m.getSearchProxy()).toEqual(manual);
	});

	it('runs once: a network proxy set after the split stays on', async () => {
		const m = await loadWith({
			proxy: manual,
			searchProxy: { mode: 'network', url: '', bypass: '' }
		});
		expect(m.getSettings().proxy).toEqual(manual);
		expect(m.getSearchProxy()).toEqual(manual);
	});

	it('gives a new install no proxy, with search following the network proxy', async () => {
		localStorage.removeItem(SETTINGS_KEY);
		vi.resetModules();
		const m = await import('#lib/stores/settings.ts');
		expect(m.getSettings().proxy.mode).toBe('none');
		expect(m.getSettings().searchProxy.mode).toBe('network');
		expect(m.getSearchProxy().mode).toBe('none');
		expect(m.getSettings().sandboxNetAccess).toBe('lan');
	});

	it('resolves a search proxy of none to no proxy even with a network proxy on', async () => {
		const m = await loadWith({
			proxy: manual,
			searchProxy: { mode: 'none', url: 'http://ignored', bypass: '' }
		});
		expect(m.getSearchProxy().mode).toBe('none');
	});
});

describe('load-time skills defaults', () => {
	let priorRaw: string | null;

	beforeEach(() => {
		priorRaw = localStorage.getItem(SETTINGS_KEY);
	});

	afterEach(() => {
		if (priorRaw === null) localStorage.removeItem(SETTINGS_KEY);
		else localStorage.setItem(SETTINGS_KEY, priorRaw);
		vi.resetModules();
	});

	const loadWith = async (stored: Record<string, unknown>) => freshSettings(stored);

	it('gives an install from before skills the defaults', async () => {
		const m = await loadWith({ theme: 'dark' });
		expect(m.getSettings().skills).toEqual(m.defaultSkills);
	});

	it('fills in a field added after the block was stored', async () => {
		const m = await loadWith({ skills: { disabled: ['x'] } });
		expect(m.getSettings().skills).toEqual({ ...m.defaultSkills, disabled: ['x'] });
	});
});

describe('load-time Shell Full access default migration', () => {
	const loadWith = async (stored: Record<string, unknown>) =>
		(await freshSettings(stored)).getSettings();

	afterEach(() => {
		localStorage.removeItem(SETTINGS_KEY);
		vi.resetModules();
	});

	it('carries the old Code-mode default over, and drops the old key', async () => {
		const s = await loadWith({ shellCodeModeDefault: true });
		expect(s.shellFullAccessDefault).toBe(true);
		expect('shellCodeModeDefault' in s).toBe(false);
	});

	it('defaults to Read-only when neither key is stored', async () => {
		expect((await loadWith({})).shellFullAccessDefault).toBe(false);
	});

	it('prefers the new key once it has been written', async () => {
		const s = await loadWith({ shellCodeModeDefault: true, shellFullAccessDefault: false });
		expect(s.shellFullAccessDefault).toBe(false);
	});
});

describe('chatTurnMaxIterations', () => {
	it('uses the setting for a normal turn (default 15) and returns null when disabled', () => {
		expect(getSettings().chatMaxIterations).toBe(15);
		expect(getSettings().chatMaxIterationsEnabled).toBe(true);
		expect(chatTurnMaxIterations(15, false, true)).toBe(15);
		expect(chatTurnMaxIterations(60, false, true)).toBe(60);
		expect(chatTurnMaxIterations(15, false, false)).toBeNull();
	});

	it('gives deep research at least 25 when enabled, and null (unlimited) when disabled', () => {
		expect(chatTurnMaxIterations(15, true, true)).toBe(25);
		expect(chatTurnMaxIterations(60, true, true)).toBe(60);
		expect(chatTurnMaxIterations(15, true, false)).toBeNull();
	});

	it('clamps a stored value into 5–500', () => {
		expect(chatTurnMaxIterations(0, false, true)).toBe(5);
		expect(chatTurnMaxIterations(5000, false, true)).toBe(500);
		expect(chatTurnMaxIterations(Number.NaN, false, true)).toBe(15);
	});
});

describe('code & shell default step limits', () => {
	it('defaults Code and Shell step limits to disabled with remembered 40', () => {
		const s = getSettings();
		expect(s.codeMaxIterations).toBe(40);
		expect(s.codeMaxIterationsEnabled).toBe(false);
		expect(s.shellMaxIterations).toBe(40);
		expect(s.shellMaxIterationsEnabled).toBe(false);
		expect(s.stepLimitsMigrated).toBe(true);
	});
});

describe('code helpers setting', () => {
	let priorRaw: string | null;

	beforeEach(() => {
		priorRaw = localStorage.getItem(SETTINGS_KEY);
	});

	afterEach(() => {
		if (priorRaw === null) localStorage.removeItem(SETTINGS_KEY);
		else localStorage.setItem(SETTINGS_KEY, priorRaw);
		vi.resetModules();
	});

	const loadWith = async (stored: Record<string, unknown> | null) => freshSettings(stored);

	it('starts with every helper off', async () => {
		expect((await loadWith(null)).getSettings().codeHelpers).toEqual({});
	});

	it('keeps only true/false switches from storage', async () => {
		expect((await loadWith({ codeHelpers: 'x' })).getSettings().codeHelpers).toEqual({});
		expect(
			(await loadWith({ codeHelpers: { '3d': true, off: false, bad: 1 } })).getSettings()
				.codeHelpers
		).toEqual({ '3d': true, off: false });
	});

	it('turns one helper on without touching the others', async () => {
		const fresh = await loadWith({ codeHelpers: { a: true } });
		fresh.setCodeHelper('b', true);
		fresh.setCodeHelper('a', false);
		expect(fresh.getSettings().codeHelpers).toEqual({ a: false, b: true });
	});
	it('starts with no helper config, and keeps only an object from storage', async () => {
		expect((await loadWith(null)).getSettings().codeHelperConfig).toEqual({});
		expect((await loadWith({ codeHelperConfig: 'x' })).getSettings().codeHelperConfig).toEqual({});
		expect((await loadWith({ codeHelperConfig: [1] })).getSettings().codeHelperConfig).toEqual({});
		expect(
			(await loadWith({ codeHelperConfig: { search: { rerank: null } } })).getSettings()
				.codeHelperConfig
		).toEqual({ search: { rerank: null } });
	});

	it('drops a config entry that is not plain JSON', async () => {
		const { jsonRecord } = await loadWith(null);
		const cycle: Record<string, unknown> = {};
		cycle.self = cycle;
		expect(jsonRecord({ fn: () => 1, cycle, ok: { n: 1 } })).toEqual({ ok: { n: 1 } });
	});

	it('stores one helper’s config as a plain clone, leaving the others', async () => {
		const fresh = await loadWith({ codeHelperConfig: { a: 1 } });
		const live = new Proxy({ url: 'http://box' }, {});
		fresh.setCodeHelperConfig('b', live);
		const stored = fresh.getSettings().codeHelperConfig;
		expect(stored).toEqual({ a: 1, b: { url: 'http://box' } });
		expect(stored.b).not.toBe(live);
		expect(() => structuredClone(fresh.getSettings())).not.toThrow();
	});
});

describe('camera settings', () => {
	let priorRaw: string | null;

	beforeEach(() => {
		priorRaw = localStorage.getItem(SETTINGS_KEY);
	});

	afterEach(() => {
		if (priorRaw === null) localStorage.removeItem(SETTINGS_KEY);
		else localStorage.setItem(SETTINGS_KEY, priorRaw);
		vi.resetModules();
	});

	const loadWith = async (stored: Record<string, unknown> | null) => freshSettings(stored);

	const camera = {
		id: 'k1',
		name: 'Kitchen',
		source: {
			kind: 'rtsp',
			url: 'rtsp://cam/ch0',
			substreamUrl: null,
			username: '',
			passwordRef: null
		}
	};

	it('start with no cameras, no trusted servers and a week of log', async () => {
		const s = (await loadWith(null)).getSettings();
		expect(s.cameras).toEqual([]);
		expect(s.cameraTrustedServers).toEqual([]);
		expect(s.cameraEventRetentionDays).toBe(7);
	});

	it('load a blob from before cameras existed with the defaults', async () => {
		const s = (await loadWith({ theme: 'dark' })).getSettings();
		expect(s.theme).toBe('dark');
		expect(s.cameras).toEqual([]);
		expect(s.cameraEventRetentionDays).toBe(7);
	});

	it('fill in fields a stored camera lacks, and drop what is not a camera', async () => {
		const fresh = await loadWith({
			cameras: [camera, 'junk', { name: 'no id' }],
			cameraTrustedServers: ['http://lan:8080', 3],
			cameraEventRetentionDays: 'x'
		});
		const s = fresh.getSettings();
		expect(s.cameras).toEqual([
			{
				...camera,
				permission: 'ask',
				ptz: 'none',
				onvif: null,
				watcher: fresh.defaultWatcherConfig,
				caps: null,
				alerts: { enabled: false, usualPeople: 1, watchRules: [] }
			}
		]);
		expect(s.cameraTrustedServers).toEqual(['http://lan:8080']);
		expect(s.cameraEventRetentionDays).toBe(7);
	});

	it('start with alert emails off, and clean the stored addresses', async () => {
		expect((await loadWith(null)).getSettings().cameraAlerts).toEqual({
			enabled: false,
			accountId: '',
			to: []
		});
		const fresh = await loadWith({
			cameraAlerts: { enabled: true, accountId: 'a1', to: ['tim@example.com', 'nope', 7] }
		});
		expect(fresh.getCameraAlerts()).toEqual({
			enabled: true,
			accountId: 'a1',
			to: ['tim@example.com']
		});
		fresh.setCameraAlerts({
			enabled: true,
			accountId: 'a1',
			to: ['a@x.io', 'b@x.io', 'c@x.io', 'd@x.io', 'e@x.io', 'f@x.io']
		});
		expect(fresh.getCameraAlerts().to).toHaveLength(5);
	});

	it('keep watch rules to their limits when cameras are saved', async () => {
		const fresh = await loadWith(null);
		fresh.setCameras([
			{
				...camera,
				permission: 'allow',
				ptz: 'none',
				onvif: null,
				watcher: fresh.defaultWatcherConfig,
				caps: null,
				alerts: { enabled: true, usualPeople: 2, watchRules: Array(25).fill(' door ') }
			}
		] as Parameters<typeof fresh.setCameras>[0]);
		const alerts = fresh.getSettings().cameras[0].alerts;
		expect(alerts.watchRules).toHaveLength(20);
		expect(alerts.watchRules[0]).toBe('door');
	});

	it('store a plain copy, not the object handed in', async () => {
		const fresh = await loadWith(null);
		const list = [
			{
				...camera,
				permission: 'allow' as const,
				ptz: 'none' as const,
				onvif: null,
				watcher: { ...fresh.defaultWatcherConfig },
				caps: null
			}
		] as Parameters<typeof fresh.setCameras>[0];
		fresh.setCameras(list);
		list[0].name = 'Changed';
		expect(fresh.getSettings().cameras[0].name).toBe('Kitchen');
		expect(fresh.getSettings().cameras[0]).not.toBe(list[0]);
		fresh.setCameraTrustedServers(['http://lan:8080']);
		expect(fresh.getSettings().cameraTrustedServers).toEqual(['http://lan:8080']);
		fresh.setCameraEventRetentionDays(0);
		expect(fresh.getSettings().cameraEventRetentionDays).toBe(1);
		fresh.setCameraEventRetentionDays(Number.NaN);
		expect(fresh.getSettings().cameraEventRetentionDays).toBe(1);
		expect(JSON.parse(localStorage.getItem(SETTINGS_KEY)!).cameras[0].permission).toBe('allow');
	});
});

describe('job keep-awake setting', () => {
	afterEach(() => updateSettings({ jobKeepAwake: 'except-home' }));

	it('defaults to leaving out Home card jobs', () => {
		expect(getJobKeepAwake()).toBe('except-home');
	});

	it('reads back each choice', () => {
		for (const v of ['all', 'never', 'except-home'] as const) {
			updateSettings({ jobKeepAwake: v });
			expect(getJobKeepAwake()).toBe(v);
		}
	});

	it('reads an unknown stored value as the default', () => {
		updateSettings({ jobKeepAwake: 'sometimes' as JobKeepAwake });
		expect(getJobKeepAwake()).toBe('except-home');
	});
});
