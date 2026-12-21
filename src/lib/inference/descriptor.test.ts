import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import {
	getChatTemplateKwargs,
	getSamplingParams,
	recordFacts,
	setActiveLocalModel,
	setServerKey,
	updateInferenceBackend,
	updateSettings
} from '#lib/stores/settings.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import {
	__resetOpenRouterCatalogForTests,
	setOpenRouterCatalog
} from '#lib/stores/openrouterCatalog.svelte.ts';
import { forgetApiKey, markApiKeyProblem } from '#lib/stores/apiKeyMemory.ts';

/** Reset the persisted settings store to a known local-mode baseline. */
function resetToLocalDefaults(): void {
	updateSettings({ contextSize: 32768, thinkingEnabled: true, reasoningEffort: null });
	updateInferenceBackend({
		mode: 'local',
		remoteBaseUrl: '',
		remoteApiKey: '',
		remoteServers: [],
		remoteModelId: '',
		remoteBackendKind: null,
		remoteSampling: null,
		remoteReasoning: null,
		remoteParallel: null,
		allowParallelInference: false,
		openrouterReasoningEffort: null
	});
	__resetOpenRouterCatalogForTests();
	setActiveLocalModel('Qwen3.5-9B-Q4_K_M.gguf');
}

beforeEach(resetToLocalDefaults);

describe('resolveBackendDescriptor — local', () => {
	it('resolves the managed local Qwen backend', () => {
		const d = resolveBackendDescriptor();
		expect(d.kind).toBe('local');
		expect(d.baseUrl).toBe('http://127.0.0.1:8765');
		expect(d.apiKey).toBeUndefined();
		expect(d.modelId).toBe('default');
		expect(d.contextSize).toBe(32768);
		expect(d.vision).toBe(true);
		expect(d.qwenTuning).toBe(true);
		expect(d.samplingFamily).toBe('qwen3.5');
		expect(d.discoveredSampling).toBeNull();
		expect(d.reasoningMode).toEqual({ kind: 'template-kwarg', kwarg: 'enable_thinking' });
		expect(d.reasoningSupported).toBe(true);
		expect(d.allowParallel).toBe(false);
	});

	it('strips directory components from a full local model path', () => {
		setActiveLocalModel('/home/user/.local/share/com.haruspex.app/models/Qwen3.8-27B-IQ4_NL.gguf');
		expect(resolveBackendDescriptor().samplingFamily).toBe('qwen-dense-27b');
	});

	it('treats Ternary Bonsai 2.5 27B as the Qwen 3.8 27B it is', () => {
		setActiveLocalModel('Ternary-Bonsai-2.5-27B-Q2_0-mtp.gguf');
		const d = resolveBackendDescriptor();
		expect(d.qwenTuning).toBe(true);
		expect(d.samplingFamily).toBe('qwen-dense-27b');
		expect(d.capabilityTier).toBe('medium');
		expect(d.reasoningMode).toEqual({ kind: 'template-kwarg', kwarg: 'enable_thinking' });
		expect(d.reasoningEffort?.levels).toEqual(['low', 'medium', 'xhigh']);
	});

	it("gives Qwen4 its own sampling and effort levels, never 'off' beside enable_thinking", () => {
		setActiveLocalModel('Qwen4-35B-A3B-GSQ-RCO-IQ2_S-00001-of-00002.gguf');
		const d = resolveBackendDescriptor();
		expect(d.qwenTuning).toBe(true);
		expect(d.samplingFamily).toBe('qwen4');
		expect(d.reasoningEffort?.levels).toEqual(['low', 'high', 'xhigh']);
		expect(d.reasoningEffort?.modelDefault).toBe('high');
		expect(getSamplingParams(d, { thinkingEnabled: true, codeContext: true })).toEqual({
			temperature: 1.0,
			top_p: 0.95,
			top_k: 20,
			min_p: 0.0,
			presence_penalty: 0.0
		});
		// The template raises on `enable_thinking: false` with any effort.
		expect(getChatTemplateKwargs(d, false, 'xhigh')).toEqual({ enable_thinking: false });
		expect(getChatTemplateKwargs(d, true, 'xhigh')).toEqual({
			enable_thinking: true,
			reasoning_effort: 'xhigh'
		});
		// Qwen 3.8's `medium` is not a Qwen4 level, so the model default stands.
		expect(getChatTemplateKwargs(d, true, 'medium')).toEqual({ enable_thinking: true });
	});

	it('treats Spark-X2.6 4B as text-only, with its own sampling and effort levels', () => {
		setActiveLocalModel('Spark-X2.6-4B-Q4_K_M.gguf');
		const d = resolveBackendDescriptor();
		expect(d.qwenTuning).toBe(false);
		expect(d.vision).toBe(false);
		expect(d.samplingFamily).toBe('spark');
		expect(d.reasoningMode).toEqual({ kind: 'template-kwarg', kwarg: 'enable_thinking' });
		expect(d.reasoningEffort?.levels).toEqual(['low', 'high']);
		expect(getSamplingParams(d, { thinkingEnabled: false })).toEqual({
			temperature: 1.0,
			top_p: 0.95,
			top_k: 0,
			min_p: 0.0,
			presence_penalty: 0.0
		});
		expect(getChatTemplateKwargs(d, false, 'low')).toEqual({ enable_thinking: false });
		expect(getChatTemplateKwargs(d, true, 'low')).toEqual({
			enable_thinking: true,
			reasoning_effort: 'low'
		});
	});

	it('uses Gemma 4 sampling without Qwen presence_penalty for local Gemma 4 models', () => {
		setActiveLocalModel('gemma-4-12b-it-UD-Q6_K_XL.gguf');
		const d = resolveBackendDescriptor();
		expect(d.kind).toBe('local');
		expect(d.qwenTuning).toBe(false);
		expect(d.samplingFamily).toBe('gemma4');
		expect(d.reasoningMode).toEqual({ kind: 'template-kwarg', kwarg: 'enable_thinking' });
		expect(d.reasoningSupported).toBe(true);
		expect(getSamplingParams(d)).toEqual({
			temperature: 1.0,
			top_p: 0.95,
			top_k: 64
		});
	});

	it('does not apply Qwen tuning or enable_thinking to an unrecognized non-Qwen local model', () => {
		setActiveLocalModel('Ternary-Bonsai-27B-Q2.gguf');
		const d = resolveBackendDescriptor();
		expect(d.kind).toBe('local');
		expect(d.qwenTuning).toBe(false);
		expect(d.samplingFamily).toBeNull();
		expect(d.reasoningMode).toEqual({ kind: 'none' });
		expect(d.reasoningSupported).toBe(false);
		expect(getSamplingParams(d)).toEqual({});
		expect(getChatTemplateKwargs(d)).toEqual({});
	});

	it('resolves as local when remote mode has a blank base URL', () => {
		updateInferenceBackend({ mode: 'remote', remoteBaseUrl: '   ' });
		expect(resolveBackendDescriptor().kind).toBe('local');
	});
});

describe('resolveBackendDescriptor — remote', () => {
	it('resolves a generic (non-Qwen) remote backend with no Qwen quirks', () => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://localhost:1234/',
			remoteApiKey: 'sk-abc',
			remoteModelId: 'llama-3.3-70b-instruct'
		});
		recordFacts(
			'http://localhost:1234',
			'llama-3.3-70b-instruct',
			{ contextSize: 8192, vision: false },
			'manual'
		);
		const d = resolveBackendDescriptor();
		expect(d.kind).toBe('remote');
		expect(d.baseUrl).toBe('http://localhost:1234'); // trailing slash stripped
		expect(d.apiKey).toBe('sk-abc');
		expect(d.modelId).toBe('llama-3.3-70b-instruct');
		expect(d.contextSize).toBe(8192);
		expect(d.vision).toBe(false);
		expect(d.qwenTuning).toBe(false);
		expect(d.samplingFamily).toBeNull();
		expect(d.reasoningMode).toEqual({ kind: 'none' });
		expect(d.reasoningSupported).toBe(false);
	});

	it('falls back to the local context size when the remote size is unset', () => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://localhost:1234',
			remoteModelId: 'm'
		});
		expect(resolveBackendDescriptor().contextSize).toBe(32768);
	});

	it('assumes vision unless explicitly marked unsupported', () => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://localhost:1234',
			remoteModelId: 'm'
		});
		recordFacts('http://localhost:1234', 'm', { contextSize: 8192 }, 'manual');
		expect(resolveBackendDescriptor().vision).toBe(true);
	});

	/**
	 * The #195 regression, re-armed by every version bump: a remote 3.8 id
	 * matched none of the hand-written `includes()` arms, so the descriptor
	 * reported `qwenTuning: false` and `reasoningMode: none` — no
	 * `enable_thinking` kwarg was sent at all and the job could not turn
	 * reasoning off. Local-only coverage would not have caught it.
	 */
	it.each([
		'Qwen3.8-27B-IQ4_NL',
		'qwen-3.8-27b',
		'unsloth-Qwen3.8-27B.IQ4_NL',
		'Qwen3.8-27B-Instruct'
	])('identifies remote dense 27B spelled %s', (remoteModelId) => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://localhost:1234',
			remoteModelId
		});
		const d = resolveBackendDescriptor();
		expect(d.qwenTuning).toBe(true);
		expect(d.samplingFamily).toBe('qwen-dense-27b');
		expect(d.reasoningSupported).toBe(true);
		expect(d.reasoningMode).toEqual({ kind: 'template-kwarg', kwarg: 'enable_thinking' });
	});

	it('positively identifies a remote Qwen and keeps the tuning (the #172 keep-case)', () => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://localhost:1234',
			remoteModelId: 'Qwen3.5-9B-Instruct'
		});
		const d = resolveBackendDescriptor();
		expect(d.qwenTuning).toBe(true);
		expect(d.samplingFamily).toBe('qwen3.5');
		expect(d.reasoningMode).toEqual({ kind: 'template-kwarg', kwarg: 'enable_thinking' });
	});

	it('resolves the key-store reference over the legacy inline key', () => {
		updateSettings({ apiKeys: [{ id: 'key_1', name: 'Work', value: 'sk-store' }] });
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://localhost:1234',
			remoteApiKey: 'sk-inline'
		});
		setServerKey('http://localhost:1234', 'key_1');
		expect(resolveBackendDescriptor().apiKey).toBe('sk-store');
		updateSettings({ apiKeys: [] });
		setServerKey('http://localhost:1234', null);
		expect(resolveBackendDescriptor().apiKey).toBe('sk-inline');
	});

	it('threads toolchest-discovered sampling and reasoning caps', () => {
		const caps = { default: { temperature: 0.5 }, presets: [] };
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://localhost:1234',
			remoteModelId: 'some-model',
			remoteBackendKind: 'llama-toolchest',
			remoteSampling: caps,
			remoteReasoning: {
				supported: true,
				default_enabled: true,
				toggle: 'chat_template_kwargs',
				kwarg: 'thinking'
			}
		});
		const d = resolveBackendDescriptor();
		expect(d.discoveredSampling).toEqual(caps);
		expect(d.reasoningMode).toEqual({ kind: 'template-kwarg', kwarg: 'thinking' });
		expect(d.reasoningSupported).toBe(true);
	});

	it('reports reasoning supported but undriveable for a non-kwarg toolchest toggle', () => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://localhost:1234',
			remoteBackendKind: 'llama-toolchest',
			remoteReasoning: {
				supported: true,
				default_enabled: true,
				toggle: 'reasoning_effort',
				kwarg: null
			}
		});
		const d = resolveBackendDescriptor();
		expect(d.reasoningSupported).toBe(true);
		expect(d.reasoningMode).toEqual({ kind: 'none' });
	});

	it('honors the parallel-inference toggle on remote lanes only', () => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://localhost:1234',
			allowParallelInference: true
		});
		expect(resolveBackendDescriptor().allowParallel).toBe(true);
		updateInferenceBackend({ mode: 'local' });
		expect(resolveBackendDescriptor().allowParallel).toBe(false);
	});
});

/**
 * Effort is a second axis, not a second name for on/off: Qwen 3.8 reads
 * `reasoning_effort` from inside its `enable_thinking` branch and has no
 * `none` level. The vocabulary is per-model and enforced by the template —
 * an unrecognized level raises, which llama-server returns as a 500 — so the
 * resolver's job is to produce only vocabularies it can stand behind.
 */
describe('resolveBackendDescriptor — reasoning effort', () => {
	it('offers the local dense 27B its three levels', () => {
		setActiveLocalModel('Qwen3.8-27B-IQ4_NL.gguf');
		expect(resolveBackendDescriptor().reasoningEffort).toEqual({
			transport: 'template-kwarg',
			kwarg: 'reasoning_effort',
			levels: ['low', 'medium', 'xhigh'],
			modelDefault: 'xhigh',
			mandatory: false
		});
	});

	it('offers no levels for models whose template has none', () => {
		for (const model of ['Qwen3.5-9B-IQ4_NL.gguf', 'Qwen3.6-27B-IQ4_NL.gguf', 'Mystery.gguf']) {
			setActiveLocalModel(model);
			expect(resolveBackendDescriptor().reasoningEffort, model).toBeNull();
		}
	});

	it('reads a toolchest probe vocabulary over the id guess', () => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://toolchest:3000',
			remoteModelId: 'house-model-v2',
			remoteBackendKind: 'llama-toolchest',
			remoteReasoning: {
				supported: true,
				default_enabled: true,
				toggle: 'reasoning_effort',
				kwarg: null,
				effort_levels: ['brief', 'thorough'],
				default_effort: 'brief'
			}
		});
		expect(resolveBackendDescriptor().reasoningEffort).toMatchObject({
			transport: 'template-kwarg',
			kwarg: 'reasoning_effort',
			levels: ['brief', 'thorough'],
			modelDefault: 'brief'
		});
	});

	it('sends the level as reasoning_effort when toolchest names an empty kwarg', () => {
		// llama-toolchest fills `kwarg` only for chat_template_kwargs and sends
		// "" otherwise; a kwarg named "" would make the level do nothing.
		for (const kwarg of ['', '  ']) {
			updateInferenceBackend({
				mode: 'remote',
				remoteBaseUrl: 'http://toolchest:3000',
				remoteModelId: 'house-model-v2',
				remoteBackendKind: 'llama-toolchest',
				remoteReasoning: {
					supported: true,
					default_enabled: true,
					toggle: 'reasoning_effort',
					kwarg,
					effort_levels: ['low', 'medium', 'high']
				}
			});
			expect(resolveBackendDescriptor().reasoningEffort, JSON.stringify(kwarg)).toMatchObject({
				transport: 'template-kwarg',
				kwarg: 'reasoning_effort',
				levels: ['low', 'medium', 'high']
			});
		}
	});

	/**
	 * The state that makes this a capability rather than a constant: the server
	 * named a mechanism without saying what it accepts. The id table is the only
	 * other source, and when it misses the answer is null — never a guessed
	 * list, because a wrong level is a raised exception, not a fallback.
	 */
	it('falls back to the id when a toolchest server enumerates no levels', () => {
		const remoteReasoning = {
			supported: true,
			default_enabled: true,
			toggle: 'reasoning_effort',
			kwarg: null
		};
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://toolchest:3000',
			remoteBackendKind: 'llama-toolchest',
			remoteModelId: 'Qwen3.8-27B',
			remoteReasoning
		});
		expect(resolveBackendDescriptor().reasoningEffort).toMatchObject({
			levels: ['low', 'medium', 'xhigh']
		});

		updateInferenceBackend({ remoteModelId: 'house-model-v2' });
		expect(resolveBackendDescriptor().reasoningEffort).toBeNull();
	});

	it('resolves levels from the model id on a plain remote server', () => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://localhost:1234',
			remoteModelId: 'Qwen3.8-27B-IQ4_NL'
		});
		expect(resolveBackendDescriptor().reasoningEffort).toMatchObject({
			levels: ['low', 'medium', 'xhigh']
		});
	});

	it('resolves a per-job override from its own persisted probe caps', () => {
		const d = resolveBackendDescriptor({
			baseUrl: 'http://toolchest:3000',
			modelId: 'house-model-v2',
			discovered: {
				reasoning: {
					supported: true,
					default_enabled: true,
					toggle: 'reasoning_effort',
					kwarg: null,
					effort_levels: ['brief', 'thorough'],
					default_effort: 'brief'
				}
			}
		});
		expect(d.reasoningEffort).toMatchObject({ levels: ['brief', 'thorough'] });
	});

	it('gives a per-job OpenRouter override no vocabulary to offer', () => {
		// A job override carries no catalog, and OpenRouter levels only come
		// from one. The model's own default applies, as it did before.
		const d = resolveBackendDescriptor({
			baseUrl: 'https://openrouter.ai/api',
			modelId: 'openai/o3'
		});
		expect(d.reasoningEffort).toBeNull();
	});
});

describe('resolveBackendDescriptor — OpenRouter', () => {
	beforeEach(() => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'https://openrouter.ai/api',
			remoteApiKey: 'sk-or-test',
			remoteModelId: 'openai/o3',
			remoteBackendKind: 'openrouter',
			openrouterReasoningEffort: null
		});
		recordFacts(
			'https://openrouter.ai/api',
			'openai/o3',
			{ contextSize: 200000, vision: false },
			'manual'
		);
		setOpenRouterCatalog([
			{
				id: 'openai/o3',
				name: 'o3',
				context_length: 200000,
				architecture: { input_modalities: ['text'], output_modalities: ['text'] },
				supported_parameters: ['tools', 'reasoning'],
				pricing: { prompt: '0.001', completion: '0.003', request: '0' },
				reasoning: {
					supported_efforts: ['high', 'medium', 'low'],
					default_effort: 'medium',
					default_enabled: true,
					mandatory: false
				},
				expiration_date: null
			}
		]);
		// Effort is one shared setting now; the per-backend field survives only
		// as the load-time migration source.
		updateSettings({ reasoningEffort: 'high' });
	});

	it('resolves catalog metadata into the descriptor', () => {
		const d = resolveBackendDescriptor();
		expect(d.kind).toBe('openrouter');
		expect(d.baseUrl).toBe('https://openrouter.ai/api');
		expect(d.modelId).toBe('openai/o3');
		expect(d.contextSize).toBe(200000);
		expect(d.vision).toBe(false);
		expect(d.qwenTuning).toBe(false);
		expect(d.reasoningMode).toEqual({
			kind: 'openrouter-effort',
			effort: 'high',
			mandatory: false
		});
		expect(d.reasoningSupported).toBe(true);
	});

	it('falls back to the model default effort when the user picked none', () => {
		updateSettings({ reasoningEffort: null });
		expect(resolveBackendDescriptor().reasoningMode).toEqual({
			kind: 'openrouter-effort',
			effort: 'medium',
			mandatory: false
		});
	});

	it('reports no reasoning mode when the model is not in the catalog', () => {
		updateInferenceBackend({ remoteModelId: 'mystery/model' });
		const d = resolveBackendDescriptor();
		expect(d.reasoningMode).toEqual({ kind: 'none' });
		expect(d.reasoningSupported).toBe(false);
	});

	it('detects OpenRouter by URL even without the probed backend kind', () => {
		updateInferenceBackend({ remoteBackendKind: null });
		expect(resolveBackendDescriptor().kind).toBe('openrouter');
	});
});

describe('resolveBackendDescriptor — calibration key', () => {
	it('names the tokenizer: the local model, or the remote server and model', () => {
		const nine = resolveBackendDescriptor().calibrationKey;
		setActiveLocalModel('Qwen3.8-27B-IQ4_NL.gguf');
		const big = resolveBackendDescriptor().calibrationKey;
		expect(nine).not.toBe(big);
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://compute:3000/',
			remoteModelId: 'qwen3.8-27b'
		});
		const remote = resolveBackendDescriptor().calibrationKey;
		expect(remote).toBe('http://compute:3000|qwen3.8-27b');
		// A session override on the same server and model shares what it learned.
		expect(
			resolveBackendDescriptor({ baseUrl: 'http://compute:3000', modelId: 'qwen3.8-27b' })
				.calibrationKey
		).toBe(remote);
	});
});

describe('resolveBackendDescriptor — per-job override', () => {
	it('builds the descriptor from the override fields', () => {
		updateSettings({ apiKeys: [{ id: 'key_or', name: 'OR', value: 'sk-from-store' }] });
		const d = resolveBackendDescriptor({
			baseUrl: 'http://compute:3000/',
			apiKeyId: 'key_or',
			apiKey: 'sk-legacy-inline',
			modelId: 'qwen3.5-27b',
			contextSize: 131072,
			visionSupported: false
		});
		expect(d.kind).toBe('remote');
		expect(d.baseUrl).toBe('http://compute:3000');
		expect(d.apiKey).toBe('sk-from-store'); // key store wins over inline
		expect(d.modelId).toBe('qwen3.5-27b');
		expect(d.contextSize).toBe(131072);
		expect(d.vision).toBe(false);
		// A Qwen override model keeps the tuning (mirrors the remote-Qwen case).
		expect(d.qwenTuning).toBe(true);
		expect(d.reasoningMode).toEqual({ kind: 'template-kwarg', kwarg: 'enable_thinking' });
		updateSettings({ apiKeys: [] });
	});

	it('ignores an override with a blank base URL', () => {
		expect(resolveBackendDescriptor({ baseUrl: '   ' }).kind).toBe('local');
	});

	it('falls back to the global context size and vision when the override omits them', () => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://settings-server:9999',
			remoteModelId: 'm'
		});
		recordFacts('http://settings-server:9999', 'm', { contextSize: 4096, vision: false }, 'manual');
		const d = resolveBackendDescriptor({ baseUrl: 'http://job-server:3000' });
		expect(d.contextSize).toBe(4096);
		expect(d.vision).toBe(false);
	});

	it('never inherits the global backend model quirks (override-fallback isolation)', () => {
		// Settings: a toolchest remote Qwen with discovered sampling + reasoning
		// caps — maximally quirky. The override points at a different server
		// with a non-Qwen model and must inherit NONE of it.
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://settings-server:9999',
			remoteModelId: 'Qwen3.5-9B-Instruct',
			remoteBackendKind: 'llama-toolchest',
			remoteSampling: { default: { temperature: 0.1 }, presets: [] },
			remoteReasoning: {
				supported: true,
				default_enabled: true,
				toggle: 'chat_template_kwargs',
				kwarg: 'enable_thinking'
			}
		});
		const d = resolveBackendDescriptor({
			baseUrl: 'http://job-server:3000',
			modelId: 'llama-3.3-70b-instruct'
		});
		expect(d.qwenTuning).toBe(false);
		expect(d.samplingFamily).toBeNull();
		expect(d.discoveredSampling).toBeNull();
		expect(d.reasoningMode).toEqual({ kind: 'none' });
		expect(getSamplingParams(d)).toEqual({});
		expect(getChatTemplateKwargs(d)).toEqual({});
	});

	it('treats an openrouter.ai override as OpenRouter without catalog metadata', () => {
		const d = resolveBackendDescriptor({
			baseUrl: 'https://openrouter.ai/api',
			modelId: 'anthropic/claude-sonnet-5'
		});
		expect(d.kind).toBe('openrouter');
		expect(d.reasoningMode).toEqual({ kind: 'none' });
	});
});

describe('per-job override — the saved server fills what it leaves blank', () => {
	const MM = 'https://api.minimax.io';
	const M = 'MiniMax-M3.1-Flash';
	const job = (over: Record<string, unknown> = {}) =>
		resolveBackendDescriptor({ baseUrl: `${MM}/v1`, modelId: M, ...over });

	beforeEach(() => {
		updateSettings({
			contextSize: 32768,
			apiKeys: [
				{ id: 'k_mm', name: 'MiniMax', value: 'sk-mm' },
				{ id: 'k_job', name: 'Job', value: 'sk-job' }
			]
		});
		updateInferenceBackend({ mode: 'local', remoteServers: [] });
	});

	afterEach(() => {
		updateSettings({ apiKeys: [] });
		updateInferenceBackend({ remoteServers: [] });
	});

	it("takes a blank context from the saved model's size", () => {
		recordFacts(MM, M, { contextSize: 196608 }, 'manual');
		expect(job().contextSize).toBe(196608);
		expect(job({ contextSize: 0 }).contextSize).toBe(196608);
	});

	it("keeps the job's own context over the saved one", () => {
		recordFacts(MM, M, { contextSize: 196608 }, 'manual');
		expect(job({ contextSize: 65536 }).contextSize).toBe(65536);
	});

	it('falls back to the Settings size when nothing is saved for the model', () => {
		recordFacts(MM, 'another-model', { contextSize: 196608 }, 'manual');
		expect(job().contextSize).toBe(32768);
	});

	it("takes blank vision from the saved model, keeps the job's own, else Settings", () => {
		expect(job().vision).toBe(true);
		recordFacts(MM, M, { vision: false }, 'manual');
		expect(job().vision).toBe(false);
		expect(job({ visionSupported: true }).vision).toBe(true);
	});

	it("takes the saved server's key when the job names none", () => {
		setServerKey(MM, 'k_mm');
		expect(job().apiKey).toBe('sk-mm');
	});

	it("keeps the job's own key id, or its legacy inline key, over the server's", () => {
		setServerKey(MM, 'k_mm');
		expect(job({ apiKeyId: 'k_job' }).apiKey).toBe('sk-job');
		expect(job({ apiKey: 'sk-inline' }).apiKey).toBe('sk-inline');
	});

	it("reports a server key the secret store has lost, as a job's own would", () => {
		updateSettings({ apiKeys: [{ id: 'k_lost', name: 'MiniMax', value: '', stored: true }] });
		setServerKey(MM, 'k_lost');
		markApiKeyProblem('k_lost', 'missing');
		const d = job();
		expect(d.apiKey).toBeUndefined();
		expect(d.apiKeyError).toBe(
			'The API key "MiniMax" is missing from the secret store. Enter it again in Settings → API keys.'
		);
		forgetApiKey('k_lost');
	});

	it('gives no key, and no error, for a server whose key was deleted', () => {
		setServerKey(MM, 'k_deleted');
		const d = job();
		expect(d.apiKey).toBeUndefined();
		expect(d.apiKeyError).toBeUndefined();
	});
});

/**
 * The bug behind `plan/archive/job-observability/`: an overnight coding job ran
 * against a model whose id matched none of the built-in Qwen substrings, so
 * the descriptor reported `reasoningMode: none` and the request carried no
 * `enable_thinking` kwarg at all. The server's default (reasoning on) applied
 * and nothing in the app could turn it off. The fix is that a job persists
 * what its probe reported, and probe data outranks the id guess.
 */
describe('per-job override — discovered capabilities', () => {
	// Deliberately outside every lineup pattern. This fixture used to be
	// `qwen3.8-27b-instruct`, which stopped being unrecognized the moment the
	// 3.8 lineup landed — the very drift these tests exist to catch.
	const unknownModel = 'mixtral-8x22b-instruct';

	it('sends the reported kwarg for a model no id-matching would recognize', () => {
		const d = resolveBackendDescriptor({
			baseUrl: 'http://toolchest:3000',
			modelId: unknownModel,
			discovered: {
				reasoning: {
					supported: true,
					default_enabled: true,
					toggle: 'chat_template_kwargs',
					kwarg: 'enable_thinking'
				}
			}
		});
		// Still not a recognized family — the tuned sampling profile stays off.
		expect(d.samplingFamily).toBeNull();
		expect(d.qwenTuning).toBe(false);
		// But reasoning is now drivable, which is the entire point.
		expect(d.reasoningSupported).toBe(true);
		expect(d.reasoningMode).toEqual({ kind: 'template-kwarg', kwarg: 'enable_thinking' });
		expect(getChatTemplateKwargs(d, false)).toEqual({ enable_thinking: false });
	});

	it('honors a non-standard kwarg name rather than assuming enable_thinking', () => {
		const d = resolveBackendDescriptor({
			baseUrl: 'http://toolchest:3000',
			modelId: unknownModel,
			discovered: {
				reasoning: {
					supported: true,
					default_enabled: false,
					toggle: 'chat_template_kwargs',
					kwarg: 'thinking'
				}
			}
		});
		expect(getChatTemplateKwargs(d, true)).toEqual({ thinking: true });
	});

	it('sends no kwarg when the server names a toggle we cannot drive', () => {
		// Reporting support we can't actuate is worse than reporting none:
		// guessing `enable_thinking` at a server that named `reasoning_effort`
		// would send a kwarg it ignores while the UI claims the toggle works.
		const d = resolveBackendDescriptor({
			baseUrl: 'http://toolchest:3000',
			modelId: unknownModel,
			discovered: {
				reasoning: { supported: true, default_enabled: true, toggle: 'reasoning_effort' }
			}
		});
		expect(d.reasoningSupported).toBe(true);
		expect(d.reasoningMode).toEqual({ kind: 'none' });
		expect(getChatTemplateKwargs(d, false)).toEqual({});
	});

	it('probe data overrides the id guess, in both directions', () => {
		// A Qwen-looking id whose server reports no reasoning support: believe
		// the server, not the substring.
		const d = resolveBackendDescriptor({
			baseUrl: 'http://toolchest:3000',
			modelId: 'qwen3.6-27b',
			discovered: {
				reasoning: { supported: false, default_enabled: false, toggle: 'none' }
			}
		});
		expect(d.reasoningSupported).toBe(false);
		expect(d.reasoningMode).toEqual({ kind: 'none' });
		// The sampling family still comes from the id — it is a statement about
		// which tuned profile fits, not about server capability.
		expect(d.samplingFamily).toBe('qwen-dense-27b');
	});

	it('carries discovered sampling into the descriptor', () => {
		const d = resolveBackendDescriptor({
			baseUrl: 'http://toolchest:3000',
			modelId: unknownModel,
			discovered: {
				sampling: {
					default: { temperature: 0.42 },
					presets: [{ name: 'thinking', temperature: 0.31 }]
				}
			}
		});
		expect(d.discoveredSampling?.default.temperature).toBe(0.42);
		// And it is actually used: the server's preset, not a built-in.
		expect(getSamplingParams(d, { thinkingEnabled: true }).temperature).toBe(0.31);
	});

	it('ignores discovered reasoning caps for an OpenRouter override', () => {
		// OpenRouter drives reasoning with the `reasoning.effort` param, never
		// chat_template_kwargs, so a discovered kwarg must not be sent there.
		const d = resolveBackendDescriptor({
			baseUrl: 'https://openrouter.ai/api',
			modelId: 'some/model',
			discovered: {
				reasoning: {
					supported: true,
					default_enabled: true,
					toggle: 'chat_template_kwargs',
					kwarg: 'enable_thinking'
				}
			}
		});
		expect(d.reasoningMode).toEqual({ kind: 'none' });
		expect(getChatTemplateKwargs(d, false)).toEqual({});
	});

	it('keeps the id-based fallback when the override was never probed', () => {
		const d = resolveBackendDescriptor({
			baseUrl: 'http://compute:3000',
			modelId: 'qwen3.5-27b'
		});
		expect(d.reasoningMode).toEqual({ kind: 'template-kwarg', kwarg: 'enable_thinking' });
		expect(d.discoveredSampling).toBeNull();
	});
});

describe('resolveBackendDescriptor — lane per model', () => {
	it('names the model when a toolchest probe reported its slots', () => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://tc:3000',
			remoteBackendKind: 'llama-toolchest',
			remoteModelId: 'qwen',
			remoteParallel: 2,
			allowParallelInference: true
		});
		const d = resolveBackendDescriptor();
		expect(d.laneModel).toBe('qwen');
		expect(d.parallelSlots).toBe(2);
	});

	it('shares the URL lane for a remote server with no slot count', () => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://vllm:8000',
			remoteBackendKind: 'openai-compat',
			remoteModelId: 'qwen',
			remoteParallel: null
		});
		expect(resolveBackendDescriptor().laneModel).toBeNull();
	});

	it("takes an override's slots from its probe, over the Settings toggle", () => {
		updateInferenceBackend({ allowParallelInference: true });
		const one = resolveBackendDescriptor({
			baseUrl: 'http://tc:3000',
			modelId: 'coder',
			discovered: { parallel: 1 }
		});
		expect(one).toMatchObject({ allowParallel: false, parallelSlots: 1, laneModel: 'coder' });
		const never = resolveBackendDescriptor({ baseUrl: 'http://tc:3000', modelId: 'coder' });
		expect(never).toMatchObject({ allowParallel: true, parallelSlots: null, laneModel: null });
	});

	it('never gives the local backend a model lane', () => {
		expect(resolveBackendDescriptor().laneModel).toBeNull();
	});
});

describe('#172 regression pin — remote non-Qwen gets no Qwen-isms', () => {
	it('produces empty template kwargs and no sampling profile', () => {
		// The exact bug class: Qwen-tuned sampling params + enable_thinking
		// leaked to remote non-Qwen models. The descriptor is the only reader
		// of backend identity now — if anyone re-scatters the logic, this
		// pins the contract at the seam.
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://localhost:1234',
			remoteModelId: 'llama-3.3-70b-instruct',
			remoteBackendKind: null,
			remoteSampling: null,
			remoteReasoning: null
		});
		const d = resolveBackendDescriptor();
		expect(d.qwenTuning).toBe(false);
		expect(getChatTemplateKwargs(d)).toEqual({});
		expect(getChatTemplateKwargs(d, true)).toEqual({});
		expect(getSamplingParams(d)).toEqual({});
		expect(getSamplingParams(d, { codeContext: true })).toEqual({});
		expect(getSamplingParams(d, { thinkingEnabled: true })).toEqual({});
	});
});

describe('resolveBackendDescriptor — Anthropic', () => {
	const claude = {
		supported: true,
		default_enabled: true,
		toggle: 'effort',
		kwarg: null,
		effort_levels: ['low', 'medium', 'high', 'xhigh', 'max'],
		default_effort: 'medium'
	};

	it('is told by its host and drives effort from the probed levels', () => {
		updateSettings({ reasoningEffort: 'xhigh' });
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'https://api.anthropic.com',
			remoteModelId: 'claude-opus-5-5',
			remoteReasoning: claude
		});
		const d = resolveBackendDescriptor();
		expect(d.kind).toBe('anthropic');
		expect(d.reasoningMode).toEqual({
			kind: 'openrouter-effort',
			effort: 'xhigh',
			mandatory: false
		});
		expect(d.reasoningEffort?.levels).toEqual(claude.effort_levels);
		expect(d.qwenTuning).toBe(false);
		expect(getChatTemplateKwargs(d)).toEqual({});
	});

	it('falls back to the model default for a level Claude lacks', () => {
		updateSettings({ reasoningEffort: 'minimal' });
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'https://api.anthropic.com/v1',
			remoteModelId: 'claude-sonnet-5-5',
			remoteBackendKind: 'anthropic',
			remoteReasoning: claude
		});
		expect(resolveBackendDescriptor().reasoningMode).toEqual({
			kind: 'openrouter-effort',
			effort: 'medium',
			mandatory: false
		});
	});

	it('resolves a per-job override on the Anthropic API', () => {
		const d = resolveBackendDescriptor({
			baseUrl: 'https://api.anthropic.com',
			modelId: 'claude-haiku-5-5',
			discovered: { reasoning: claude, sampling: null, parallel: null }
		});
		expect(d.kind).toBe('anthropic');
		expect(d.reasoningSupported).toBe(true);
		expect(d.reasoningEffort?.transport).toBe('openrouter');
	});

	it('does not take a look-alike host for Anthropic', () => {
		updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'https://api.anthropic.com.example.net',
			remoteModelId: 'claude-opus-5-5'
		});
		expect(resolveBackendDescriptor().kind).toBe('remote');
	});
});
