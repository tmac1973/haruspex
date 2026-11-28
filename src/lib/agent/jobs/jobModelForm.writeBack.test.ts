import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

import {
	emptyModelForm,
	modelColumnsFromForm,
	modelFormFromColumns,
	writeBackModelForm,
	writeBackModelForms,
	type JobModelForm
} from './jobModelForm';
import type { ModelColumns } from './chainModel';
import {
	getSettings,
	recordFacts,
	setServerKey,
	updateInferenceBackend
} from '#lib/stores/settings.ts';
import { findServer, modelFacts, serverKeyId } from '#lib/stores/savedServers.ts';

const BOX = 'http://box:3000';
const OTHER = 'http://other:8080';
const M = 'MiniMax-M3.1-Flash';
const inf = () => getSettings().inferenceBackend;

function remoteForm(over: Partial<JobModelForm> = {}): JobModelForm {
	return { ...emptyModelForm('remote'), baseUrl: BOX, modelId: M, ...over };
}

/** An older job that stored its own context, vision and key. */
const oldJob: ModelColumns = {
	model_remote_base_url: BOX,
	model_remote_api_key: null,
	model_remote_api_key_id: 'job-key',
	model_remote_model_id: M,
	model_remote_context_size: 65536,
	model_remote_vision_supported: false,
	model_advanced: null
};

beforeEach(() => {
	updateInferenceBackend({ remoteServers: [] });
});

describe('writeBackModelForm', () => {
	it('saves a typed size on the server as typed, and stores a blank', () => {
		const out = writeBackModelForm(remoteForm({ contextSize: 196608, contextTouched: true }));
		expect(modelFacts(inf(), BOX, M)).toMatchObject({
			contextSize: 196608,
			contextSource: 'manual'
		});
		expect(out.contextSize).toBe('');
		expect(out.contextTouched).toBe(false);
		expect(modelColumnsFromForm(out).model_remote_context_size).toBeNull();
	});

	it('saves typed vision on the server and stores auto', () => {
		const out = writeBackModelForm(remoteForm({ vision: 'yes', visionTouched: true }));
		expect(modelFacts(inf(), BOX, M)).toMatchObject({ vision: true, visionSource: 'manual' });
		expect(out.vision).toBe('auto');
	});

	it('makes a picked key the server’s key, and "No API key" clears it', () => {
		const out = writeBackModelForm(remoteForm({ apiKeyId: 'k1', keyTouched: true }));
		expect(serverKeyId(inf(), BOX)).toBe('k1');
		expect(out.apiKeyId).toBeNull();
		expect(modelColumnsFromForm(out).model_remote_api_key_id).toBeNull();
		writeBackModelForm(remoteForm({ apiKeyId: null, keyTouched: true }));
		expect(serverKeyId(inf(), BOX)).toBeNull();
	});

	it('drops a legacy inline key once a key is picked', () => {
		const out = writeBackModelForm(
			remoteForm({ apiKey: 'sk-inline', apiKeyId: 'k1', keyTouched: true })
		);
		expect(out.apiKey).toBe('');
	});

	it('leaves an untouched saved value alone', () => {
		recordFacts(BOX, M, { contextSize: 4096 }, 'auto-probe');
		setServerKey(BOX, 'k1');
		const out = writeBackModelForm(remoteForm());
		expect(modelFacts(inf(), BOX, M)).toMatchObject({ contextSize: 4096, contextSource: 'probe' });
		expect(serverKeyId(inf(), BOX)).toBe('k1');
		expect(out.contextSize).toBe('');
	});

	it('saves the server even when nothing was typed', () => {
		writeBackModelForm(remoteForm({ baseUrl: `${OTHER}/v1` }));
		expect(findServer(inf(), OTHER)).toBeDefined();
	});

	it('keeps an older job’s own context, vision and key on a re-save', () => {
		const out = writeBackModelForm(modelFormFromColumns(oldJob));
		expect(modelColumnsFromForm(out)).toMatchObject({
			model_remote_api_key_id: 'job-key',
			model_remote_context_size: 65536,
			model_remote_vision_supported: false
		});
		expect(modelFacts(inf(), BOX, M)).toBeNull();
		expect(serverKeyId(inf(), BOX)).toBeNull();
	});

	it('leaves OpenRouter and Settings forms unchanged', () => {
		const or = { ...emptyModelForm('openrouter'), modelId: 'x/y', contextSize: 1000 as const };
		expect(writeBackModelForm({ ...or, contextTouched: true })).toEqual({
			...or,
			contextTouched: true
		});
		const settings = emptyModelForm();
		expect(writeBackModelForm(settings)).toBe(settings);
		expect(inf().remoteServers).toEqual([]);
	});

	it('writes back every stage form in a job type’s config', () => {
		const cfg = writeBackModelForms({
			chain_coding_model: remoteForm({ contextSize: 32768, contextTouched: true }),
			chain_assets_model: null,
			plan_output_dir: 'plan'
		});
		expect(modelFacts(inf(), BOX, M)?.contextSize).toBe(32768);
		expect(cfg.chain_coding_model?.contextSize).toBe('');
		expect(cfg.chain_assets_model).toBeNull();
		expect(cfg.plan_output_dir).toBe('plan');
	});
});
