import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen } from '@testing-library/svelte';
import { invoke } from '@tauri-apps/api/core';
import InferenceSection from './InferenceSection.svelte';
import { invokeRouter } from '#lib/testing/invoke.ts';

vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);

const spill = vi.hoisted(() => ({ on: false }));

vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, (real) => ({
		getActiveLocalModelFilename: vi.fn(() => 'Qwen4-35B-A3B-GSQ-RCO-IQ2_S-00001-of-00002.gguf'),
		getSettings: vi.fn(() => ({
			...real.getSettings(),
			allowSpillToSystemRam: spill.on
		})),
		updateSettings: vi.fn()
	}))
);

const WARNING = /needs “Let models use system RAM” on this GPU/;

function routes(ramContext: number | null) {
	vi.mocked(invoke).mockImplementation(
		invokeRouter(
			{
				list_models: [],
				hardware_detect: { gpu_vram_mb: 16384 },
				context_fit_ceiling: 32768,
				models_ram_offload_context: ramContext
			},
			undefined
		)
	);
}

beforeEach(() => {
	vi.clearAllMocks();
	spill.on = false;
});

describe('InferenceSection system RAM warning', () => {
	it('warns when the model needs system RAM and it is off', async () => {
		routes(262144);
		render(InferenceSection);
		const warning = await screen.findByText(WARNING);
		expect(warning.getAttribute('title')).toContain('256K');
		expect(invoke).toHaveBeenCalledWith(
			'models_ram_offload_context',
			expect.objectContaining({
				modelId: 'Qwen4-35B-A3B-GSQ-RCO-IQ2_S-00001-of-00002',
				vramMb: 16384
			})
		);
	});

	it('says nothing when the model does not need it', async () => {
		routes(null);
		render(InferenceSection);
		await vi.waitFor(() =>
			expect(invoke).toHaveBeenCalledWith('models_ram_offload_context', expect.anything())
		);
		expect(screen.queryByText(WARNING)).toBeNull();
	});

	it('says nothing once system RAM is on', async () => {
		spill.on = true;
		routes(262144);
		render(InferenceSection);
		await vi.waitFor(() =>
			expect(invoke).toHaveBeenCalledWith('models_ram_offload_context', expect.anything())
		);
		expect(screen.queryByText(WARNING)).toBeNull();
	});
});
