/**
 * The job model editor's form state, and its conversion to and from the job's
 * model columns.
 *
 * Plain JSON on purpose: the same form is used by JobEditor for a job's own
 * model and inside the guided-planning editor's type config for each chained
 * stage, and type config is snapshotted and serialised.
 */
import {
	defaultModelAdvanced,
	parseModelAdvanced,
	serializeModelAdvanced,
	type DiscoveredCaps,
	type JobModelAdvanced,
	type ReasoningMode,
	type SamplingSource
} from '#lib/agent/jobs/modelAdvanced.ts';
import type { ModelColumns } from '#lib/agent/jobs/chainModel.ts';
import { isOpenRouterUrl, OPENROUTER_BASE_URL } from '#lib/openrouter.ts';
import { recordFacts, setServerKey, upsertServer } from '#lib/stores/settings.ts';

export { isOpenRouterUrl };

/** Where a job's model calls go. 'settings' follows Settings → Inference. */
export type ModelSource = 'settings' | 'remote' | 'openrouter';

export interface JobModelForm {
	source: ModelSource;
	baseUrl: string;
	apiKey: string;
	apiKeyId: string | null;
	modelId: string;
	/** '' = the size saved for this server and model, then the Settings size. */
	contextSize: number | '';
	/** 'auto' = what is saved for this server and model, then the Settings model's. */
	vision: 'auto' | 'yes' | 'no';
	/**
	 * Whether the key, context or vision was changed by hand in this edit. On
	 * save, `writeBackModelForm` moves a touched value onto the saved server
	 * and leaves the form blank, so it follows the server from then on.
	 * Absent (false) on a form just loaded from a job or session.
	 */
	keyTouched?: boolean;
	contextTouched?: boolean;
	visionTouched?: boolean;
	// Advanced model behaviour, flattened for the form. These apply even on
	// the Settings backend: a job still wants its own reasoning choice.
	reasoning: ReasoningMode;
	/** null = inherit the global effort. */
	effort: string | null;
	samplingSource: SamplingSource;
	/** Custom sampling. '' = omit the parameter from the request. */
	temperature: number | '';
	topP: number | '';
	topK: number | '';
	minP: number | '';
	presencePenalty: number | '';
	discovered: DiscoveredCaps | null;
	/**
	 * Whether the sampling source was picked by hand. Until it is, a probe that
	 * finds server-published recommendations may switch it to 'server'.
	 */
	sourceTouched: boolean;
}

function withAdvanced(form: JobModelForm, adv: JobModelAdvanced): JobModelForm {
	const p = adv.sampling.params;
	return {
		...form,
		reasoning: adv.reasoning.mode,
		effort: adv.reasoning.effort,
		samplingSource: adv.sampling.source,
		discovered: adv.discovered,
		temperature: p?.temperature ?? '',
		topP: p?.top_p ?? '',
		topK: p?.top_k ?? '',
		minP: p?.min_p ?? '',
		presencePenalty: p?.presence_penalty ?? ''
	};
}

/**
 * A new job's form: the Settings model, default behaviour. An OpenRouter form
 * starts with OpenRouter's URL, as switching to that source would set it.
 */
export function emptyModelForm(source: ModelSource = 'settings'): JobModelForm {
	return withAdvanced(
		{
			source,
			baseUrl: source === 'openrouter' ? OPENROUTER_BASE_URL : '',
			apiKey: '',
			apiKeyId: null,
			modelId: '',
			contextSize: '',
			vision: 'auto',
			reasoning: 'inherit',
			effort: null,
			samplingSource: 'profile',
			temperature: '',
			topP: '',
			topK: '',
			minP: '',
			presencePenalty: '',
			discovered: null,
			sourceTouched: false
		},
		defaultModelAdvanced()
	);
}

/** A stored job's (or stage override's) columns, as the form. */
export function modelFormFromColumns(cols: ModelColumns): JobModelForm {
	const baseUrl = cols.model_remote_base_url ?? '';
	const form = withAdvanced(
		{
			...emptyModelForm(),
			// No base URL → the job follows Settings; OpenRouter is told by URL.
			source: !baseUrl ? 'settings' : isOpenRouterUrl(baseUrl) ? 'openrouter' : 'remote',
			baseUrl,
			apiKey: cols.model_remote_api_key ?? '',
			apiKeyId: cols.model_remote_api_key_id ?? null,
			modelId: cols.model_remote_model_id ?? '',
			contextSize: cols.model_remote_context_size ?? '',
			vision:
				cols.model_remote_vision_supported == null
					? 'auto'
					: cols.model_remote_vision_supported
						? 'yes'
						: 'no'
		},
		parseModelAdvanced(cols.model_advanced)
	);
	// A STORED config is the owner's decision and a later probe must not move
	// it. A job saved before the column existed stored nothing, so its
	// 'profile' is the absence of a choice: leave it adoptable.
	form.sourceTouched = cols.model_advanced !== null;
	return form;
}

/** The form's advanced fields as the shape `model_advanced` stores. */
export function modelAdvancedOf(form: JobModelForm): JobModelAdvanced {
	const n = (v: number | '') => (v === '' ? undefined : v);
	return {
		reasoning: { mode: form.reasoning, effort: form.effort },
		sampling: {
			source: form.samplingSource,
			params: {
				temperature: n(form.temperature),
				top_p: n(form.topP),
				top_k: n(form.topK),
				min_p: n(form.minP),
				presence_penalty: n(form.presencePenalty)
			}
		},
		discovered: form.discovered
	};
}

/**
 * The form as job columns. The remote columns are written only when a
 * specific source is chosen AND a URL is set; otherwise the job follows
 * Settings (all null). `model_advanced` is written either way.
 */
export function modelColumnsFromForm(form: JobModelForm): ModelColumns {
	const url = form.source !== 'settings' ? form.baseUrl.trim() : '';
	return {
		model_remote_base_url: url || null,
		model_remote_api_key: url && form.apiKey.trim() ? form.apiKey.trim() : null,
		model_remote_api_key_id: url && form.apiKeyId ? form.apiKeyId : null,
		model_remote_model_id: url && form.modelId.trim() ? form.modelId.trim() : null,
		model_remote_context_size:
			url && typeof form.contextSize === 'number' ? form.contextSize : null,
		model_remote_vision_supported: url && form.vision !== 'auto' ? form.vision === 'yes' : null,
		model_advanced: serializeModelAdvanced(modelAdvancedOf(form))
	};
}

/** One line for a folded section. */
export function modelFormSummary(form: JobModelForm): string {
	return form.source === 'settings'
		? 'Settings default'
		: `${form.source === 'openrouter' ? 'OpenRouter' : 'Remote'} · ${form.modelId.trim() || 'no model picked'}`;
}

/** Why a chosen stage model can't be saved, or null. */
export function stageModelProblem(label: string, form: JobModelForm | null): string | null {
	if (!form || form.source === 'settings') return null;
	if (!form.baseUrl.trim() || !form.modelId.trim()) {
		return `Pick a server and a model for the ${label}, or set it back to "Same as this job".`;
	}
	return null;
}

/**
 * Remember what was changed by hand on a remote form: a touched key becomes
 * the saved server's key, a typed context size or vision is saved as typed
 * for this server and model. Returns the form with those fields blank, so the
 * job or session follows the saved server (see `resolveOverrideDescriptor`).
 * A field not touched is left as it is: an older job's own context, vision
 * and key survive a re-save on the same server. OpenRouter and Settings
 * forms are returned unchanged.
 */
export function writeBackModelForm(form: JobModelForm): JobModelForm {
	const url = form.baseUrl.trim();
	if (form.source !== 'remote' || !url) return form;
	const next: JobModelForm = {
		...form,
		keyTouched: false,
		contextTouched: false,
		visionTouched: false
	};
	upsertServer(url);
	if (form.keyTouched) {
		// One server has one key: "No API key" clears it.
		setServerKey(url, form.apiKeyId);
		next.apiKeyId = null;
		next.apiKey = '';
	}
	const modelId = form.modelId.trim();
	if (modelId && form.contextTouched && typeof form.contextSize === 'number') {
		recordFacts(url, modelId, { contextSize: form.contextSize }, 'manual');
		next.contextSize = '';
	}
	if (modelId && form.visionTouched && form.vision !== 'auto') {
		recordFacts(url, modelId, { vision: form.vision === 'yes' }, 'manual');
		next.vision = 'auto';
	}
	return next;
}

/** Whether `v` is a model form, as a job type's config holds one per stage. */
function isModelForm(v: unknown): v is JobModelForm {
	return (
		!!v &&
		typeof v === 'object' &&
		'source' in v &&
		'baseUrl' in v &&
		'modelId' in v &&
		'contextSize' in v
	);
}

/** `writeBackModelForm` for every stage form in a job type's config. */
export function writeBackModelForms<T extends Record<string, unknown>>(config: T): T {
	const next: Record<string, unknown> = { ...config };
	for (const [k, v] of Object.entries(config)) {
		if (isModelForm(v)) next[k] = writeBackModelForm(v);
	}
	return next as T;
}
