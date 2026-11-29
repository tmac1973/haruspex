import { describe, it, expect, vi } from 'vitest';

// The definition imports the pipeline, which reaches Tauri and the stores.
vi.mock('./pipeline', () => ({ runAutonomousCodingPipeline: vi.fn() }));
vi.mock('./Editor.svelte', () => ({ default: {} }));

import { autonomousCodingJobType } from './definition';

describe('editor round trip', () => {
	it("keeps a chain's findings, spec and missing art when saved from the editor", () => {
		const stored = JSON.stringify({
			plan_dir: 'plan/x/',
			open_findings: ['(d) phase-07: two rules conflict'],
			asset_spec_path: 'plan/x/assets.json',
			missing_assets: ['tower_entrance'],
			models_spec_path: 'plan/x/models.json',
			missing_models: ['tree']
		});
		const state = autonomousCodingJobType.configFromJob(stored);
		const saved = JSON.parse(autonomousCodingJobType.configToJson(state)!);
		expect(saved.open_findings).toEqual(['(d) phase-07: two rules conflict']);
		expect(saved.asset_spec_path).toBe('plan/x/assets.json');
		expect(saved.missing_assets).toEqual(['tower_entrance']);
		expect(saved.models_spec_path).toBe('plan/x/models.json');
		expect(saved.missing_models).toEqual(['tree']);
	});

	it('keeps a confined job confined, and writes nothing for one that is not', () => {
		const confined = autonomousCodingJobType.configFromJob(
			JSON.stringify({ plan_dir: 'plan/', confined: true })
		);
		expect(JSON.parse(autonomousCodingJobType.configToJson(confined)!).confined).toBe(true);
		const plain = autonomousCodingJobType.configFromJob(JSON.stringify({ plan_dir: 'plan/' }));
		expect(JSON.parse(autonomousCodingJobType.configToJson(plain)!)).not.toHaveProperty('confined');
	});

	it('writes none of them for a hand-made job', () => {
		const state = autonomousCodingJobType.configFromJob(JSON.stringify({ plan_dir: 'plan/' }));
		const saved = JSON.parse(autonomousCodingJobType.configToJson(state)!);
		expect(saved).not.toHaveProperty('open_findings');
		expect(saved).not.toHaveProperty('asset_spec_path');
		expect(saved).not.toHaveProperty('missing_assets');
		expect(saved).not.toHaveProperty('models_spec_path');
	});
});
