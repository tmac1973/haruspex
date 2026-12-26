import { beforeEach, describe, expect, it, vi } from 'vitest';
import { tick } from 'svelte';
import { fireEvent, render, screen, within } from '@testing-library/svelte';
import type { NormalizedModel, ProbeResult } from '#lib/inferenceProbe.ts';
import type { SavedServer } from '#lib/stores/settings.ts';

const probe = vi.fn<(...args: unknown[]) => Promise<ProbeResult>>();
vi.mock('#lib/inferenceProbe.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/inferenceProbe.ts')>()),
	probeInferenceServer: (...args: unknown[]) => probe(...args)
}));

import JobModelFields from './JobModelFields.svelte';
import {
	emptyModelForm,
	modelColumnsFromForm,
	modelFormFromColumns,
	type JobModelForm
} from '#lib/agent/jobs/jobModelForm.ts';
import { getSettings, updateInferenceBackend, updateSettings } from '#lib/stores/settings.ts';
import { modelFacts } from '#lib/stores/savedServers.ts';

const BOX = 'http://box:3000';
const OTHER = 'http://other:8080';
const M = 'MiniMax-M3.1-Flash';

const box: SavedServer = {
	url: BOX,
	name: 'Box',
	apiKeyId: 'k1',
	hidden: false,
	models: {
		[M]: {
			contextSize: 196608,
			contextSource: 'manual',
			vision: true,
			visionSource: 'manual',
			updatedAt: Date.UTC(2026, 10, 20)
		}
	}
};
const other: SavedServer = { url: OTHER, name: '', apiKeyId: 'k2', hidden: false, models: {} };

function model(id: string, over: Partial<NormalizedModel> = {}): NormalizedModel {
	return {
		id,
		display_name: id,
		context_size: null,
		vision_supported: null,
		loaded: true,
		parallel: null,
		reasoning: null,
		sampling: null,
		...over
	};
}

/** The form, with its fields reachable by role. */
function fields(start: JobModelForm) {
	const form = $state(start);
	render(JobModelFields, { form, name: 'src', showAdvanced: false });
	const selects = () => screen.getAllByRole('combobox') as HTMLSelectElement[];
	return {
		form,
		server: () => selects()[0],
		model: () => selects()[1],
		key: () => selects()[2],
		vision: () => selects()[selects().length - 1],
		context: () => screen.getByPlaceholderText(/blank = saved size/) as HTMLInputElement
	};
}

beforeEach(() => {
	probe.mockReset();
	updateSettings({
		apiKeys: [
			{ id: 'k1', name: 'MiniMax', value: 'sk-1' },
			{ id: 'k2', name: 'Other', value: 'sk-2' }
		]
	});
	updateInferenceBackend({ remoteServers: [box, other] });
});

describe('JobModelFields and saved servers', () => {
	it('lists saved servers by name, with Another server…', () => {
		const f = fields(emptyModelForm('remote'));
		const labels = [...f.server().options].map((o) => o.textContent?.trim());
		expect(labels).toEqual(['Select a server…', 'Box · box:3000', OTHER, 'Another server…']);
		expect(f.server().querySelector('optgroup')?.label).toBe('Saved servers');
	});

	it('starts Remote server on the server Settings uses', async () => {
		updateInferenceBackend({ mode: 'remote', remoteBaseUrl: BOX, remoteModelId: M });
		const f = fields(emptyModelForm('settings'));
		await fireEvent.click(screen.getByRole('radio', { name: /Remote server/ }));
		expect(f.form).toMatchObject({ source: 'remote', baseUrl: BOX, modelId: M });
		expect(f.server().value).toBe(BOX);
	});

	it('lists each saved model with Use, which sets its server and model', async () => {
		const f = fields(emptyModelForm('remote'));
		const list = screen.getByRole('list', { name: 'Saved servers' });
		expect(within(list).getAllByRole('listitem')).toHaveLength(1);
		await fireEvent.click(within(list).getByRole('button', { name: `Use ${M} on Box` }));
		expect(f.form).toMatchObject({ baseUrl: BOX, modelId: M });
		within(list).getByText('In use');
		expect(probe).not.toHaveBeenCalled();
	});

	it('lists a saved server’s models and picks one, before any probe', async () => {
		const f = fields(emptyModelForm('remote'));
		await fireEvent.change(f.server(), { target: { value: BOX } });
		expect([...f.model().options].map((o) => o.value)).toEqual([M]);
		expect(f.form.modelId).toBe(M);
		expect(probe).not.toHaveBeenCalled();
	});

	it('fills the saved key, size and vision without copying them into the form', async () => {
		const f = fields(emptyModelForm('remote'));
		await fireEvent.change(f.server(), { target: { value: BOX } });
		expect(f.key().value).toBe('k1');
		expect(f.form.apiKeyId).toBeNull();
		f.form.modelId = M;
		await tick();
		expect(f.context().value).toBe('196608');
		const tag = screen.getByText('Saved');
		expect(tag.getAttribute('title')).toMatch(/^Typed by you on .*Saved servers\.$/);
		within(f.vision()).getByText('Saved: yes');
		expect(f.form.contextSize).toBe('');
		expect(modelColumnsFromForm(f.form)).toMatchObject({
			model_remote_api_key_id: null,
			model_remote_context_size: null,
			model_remote_vision_supported: null
		});
	});

	it('drops the tag when a size is typed, and marks it touched', async () => {
		const f = fields({ ...emptyModelForm('remote'), baseUrl: BOX, modelId: M });
		await fireEvent.input(f.context(), { target: { value: '65536' } });
		expect(screen.queryByText('Saved')).toBeNull();
		expect(f.form).toMatchObject({ contextSize: 65536, contextTouched: true });
	});

	it('marks a picked key touched, even "No API key"', async () => {
		const f = fields({ ...emptyModelForm('remote'), baseUrl: BOX, modelId: M });
		await fireEvent.change(f.key(), { target: { value: '' } });
		expect(f.form.keyTouched).toBe(true);
		expect(f.key().value).toBe('');
	});

	it('records a pressed Probe for the picked model, replacing a typed size', async () => {
		probe.mockResolvedValue({
			base_url: BOX,
			kind: 'openai-compat',
			models: [model(M, { context_size: 131072, vision_supported: true }), model('other')],
			default_context_size: null,
			notes: '',
			engine: null
		});
		const f = fields({ ...emptyModelForm('remote'), baseUrl: BOX, modelId: M });
		await fireEvent.click(screen.getByRole('button', { name: 'Probe' }));
		await vi.waitFor(() =>
			expect(modelFacts(getSettings().inferenceBackend, BOX, M)).toMatchObject({
				contextSize: 131072,
				contextSource: 'probe'
			})
		);
		expect(probe).toHaveBeenCalledWith(BOX, 'k1', '');
		expect(modelFacts(getSettings().inferenceBackend, BOX, 'other')).toBeNull();
		expect(f.form.contextSize).toBe('');
	});

	it('moves an older job to another server with blanks, its key included', async () => {
		const f = fields(
			modelFormFromColumns({
				model_remote_base_url: BOX,
				model_remote_api_key: 'sk-inline',
				model_remote_api_key_id: null,
				model_remote_model_id: M,
				model_remote_context_size: 65536,
				model_remote_vision_supported: false,
				model_advanced: null
			})
		);
		expect(f.context().value).toBe('65536');
		await fireEvent.change(f.server(), { target: { value: OTHER } });
		expect(f.form).toMatchObject({
			apiKey: '',
			apiKeyId: null,
			contextSize: '',
			vision: 'auto'
		});
		expect(f.key().value).toBe('k2');
	});

	it('keeps an older job’s key but not its size when its model changes', async () => {
		probe.mockResolvedValue({
			base_url: BOX,
			kind: 'openai-compat',
			models: [model(M), model('qwen')],
			default_context_size: null,
			notes: '',
			engine: null
		});
		const f = fields(
			modelFormFromColumns({
				model_remote_base_url: BOX,
				model_remote_api_key: null,
				model_remote_api_key_id: 'k2',
				model_remote_model_id: M,
				model_remote_context_size: 65536,
				model_remote_vision_supported: false,
				model_advanced: null
			})
		);
		await fireEvent.click(screen.getByRole('button', { name: 'Probe' }));
		await vi.waitFor(() => expect(f.model().options.length).toBe(2));
		expect(f.form.contextSize).toBe(65536);
		await fireEvent.change(f.model(), { target: { value: 'qwen' } });
		expect(f.form).toMatchObject({ apiKeyId: 'k2', contextSize: '', vision: 'auto' });
	});
});

describe('JobModelFields and a model that thinks its own way', () => {
	/** The note under Reasoning for a job set to `off` on a model with this toggle. */
	async function noteWhenOff(toggle: string, effort_levels: string[]) {
		const reasoning = { supported: true, default_enabled: true, toggle, effort_levels };
		const form = $state({
			...emptyModelForm('remote'),
			baseUrl: OTHER,
			modelId: 'gpt-oss-20b',
			reasoning: 'off' as const,
			discovered: { reasoning, sampling: null, parallel: null }
		});
		const { container } = render(JobModelFields, { form, name: 'src', showAdvanced: true });
		const summary = screen.getByText('Advanced model behavior');
		if (!container.querySelector('.adv-hint')) await fireEvent.click(summary);
		expect(container.querySelector('.adv-hint')).not.toBeNull();
		return container.querySelector('.adv-note')?.textContent ?? null;
	}

	it('says that off is the lowest effort for one with levels only', async () => {
		expect(await noteWhenOff('reasoning_effort', ['low', 'high'])).toBe(
			"This model can't stop thinking, so off uses its lowest effort (low)."
		);
	});

	it('says nothing where off reaches the model', async () => {
		expect(await noteWhenOff('reasoning_effort', ['none', 'high'])).toBeNull();
	});

	it('says nothing for OpenRouter and Claude, which take an effort', async () => {
		expect(await noteWhenOff('effort', ['none', 'high'])).toBeNull();
	});
});
