import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/svelte';
import ModelsSection from './ModelsSection.svelte';
import { invoke } from '@tauri-apps/api/core';
import { stopServerNow } from '#lib/stores/llamaServer.svelte.ts';
import type { ModelInfo } from '#lib/ipc/gen/ModelInfo.ts';
import { invokeRouter } from '#lib/testing/invoke.ts';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);
vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);

vi.mock('#lib/models/download.ts', () => ({
	downloadModelWithProgress: vi.fn()
}));

vi.mock('#lib/stores/llamaServer.svelte.ts', () => ({
	restartServerWhenIdle: vi.fn(),
	stopServerNow: vi.fn()
}));

vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		getActiveLocalModelFilename: vi.fn(() => 'a.gguf'),
		getLegacyModelNoticeDismissed: vi.fn(() => true),
		getSettings: vi.fn(() => ({ contextSize: 8192, mtpEnabled: true })),
		setActiveLocalModel: vi.fn(),
		setLegacyModelNoticeDismissed: vi.fn(),
		updateSettings: vi.fn()
	})
);

const models: ModelInfo[] = [
	{
		id: 'model-a',
		filename: 'a.gguf',
		url: '',
		sha256: '',
		size_bytes: 5368709120,
		description: 'Model A',
		downloaded: true,
		legacy: false,
		mtp: false
	},
	{
		id: 'model-b',
		filename: 'b.gguf',
		url: '',
		sha256: '',
		size_bytes: 3221225472,
		description: 'Model B',
		downloaded: true,
		legacy: false,
		mtp: false
	}
];

beforeEach(() => {
	vi.clearAllMocks();
	vi.mocked(invoke).mockImplementation(
		invokeRouter(
			{
				list_models: models,
				get_active_model_path: '/models/a.gguf',
				get_models_dir: '/models'
			},
			undefined
		)
	);
});

/** Renders the section and waits for the mount-time model refresh. */
async function renderSection() {
	render(ModelsSection);
	await screen.findByText('Model A');
	await screen.findByText('Model B');
}

// Delete buttons render in list order: model-a (active) first, model-b second.
function deleteButtonFor(index: number) {
	return screen.getAllByText('Delete')[index];
}

describe('ModelsSection active model', () => {
	it('marks the active model from a Windows path', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter(
				{
					list_models: models,
					get_active_model_path: 'C:\\Users\\me\\models\\a.gguf',
					get_models_dir: 'C:\\Users\\me\\models'
				},
				undefined
			)
		);
		await renderSection();
		screen.getByText('active');
		// Only model-b offers Use; the active model-a doesn't.
		expect(screen.getAllByText('Use')).toHaveLength(1);
	});
});

describe('ModelsSection delete confirmation', () => {
	it('clicking Delete opens the dialog without deleting from disk', async () => {
		await renderSection();
		await fireEvent.click(deleteButtonFor(1));
		screen.getByText('Delete model?');
		screen.getByText(
			"b.gguf (3.00 GB) will be removed from disk. You'll have to download it again to use it."
		);
		expect(invoke).not.toHaveBeenCalledWith('delete_model', expect.anything());
		expect(stopServerNow).not.toHaveBeenCalled();
	});

	it('mentions stopping the server only for the active model', async () => {
		await renderSection();
		await fireEvent.click(deleteButtonFor(0));
		screen.getByText(
			"a.gguf (5.00 GB) will be removed from disk. You'll have to download it again to use it. The inference server will be stopped first."
		);
	});

	it('confirming deletes the model and closes the dialog', async () => {
		await renderSection();
		await fireEvent.click(deleteButtonFor(1));
		await fireEvent.click(screen.getByText('Delete model'));
		await waitFor(() =>
			expect(invoke).toHaveBeenCalledWith('delete_model', { filename: 'b.gguf' })
		);
		expect(stopServerNow).not.toHaveBeenCalled();
		expect(screen.queryByText('Delete model?')).toBeNull();
	});

	it('confirming for the active model stops the server first', async () => {
		await renderSection();
		await fireEvent.click(deleteButtonFor(0));
		await fireEvent.click(screen.getByText('Delete model'));
		await waitFor(() =>
			expect(invoke).toHaveBeenCalledWith('delete_model', { filename: 'a.gguf' })
		);
		expect(stopServerNow).toHaveBeenCalledTimes(1);
	});

	it('cancelling leaves the model on disk', async () => {
		await renderSection();
		await fireEvent.click(deleteButtonFor(1));
		await fireEvent.click(screen.getByText('Cancel'));
		expect(invoke).not.toHaveBeenCalledWith('delete_model', expect.anything());
		expect(screen.queryByText('Delete model?')).toBeNull();
	});
});
