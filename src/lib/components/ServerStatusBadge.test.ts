import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/svelte';
import ServerStatusBadge from './ServerStatusBadge.svelte';
import { getServerState, type ServerState } from '#lib/stores/llamaServer.svelte.ts';
import { getModelInView, type ModelInView } from '#lib/stores/modelInView.svelte.ts';
import { getLiveSettings, getSettings, type AppSettings } from '#lib/stores/settings.ts';
import { openSettings } from '#lib/stores/settingsNav.svelte.ts';
import { statusBadge } from '#lib/components/serverStatusBadge.ts';

// The real store module imports Tauri IPC and event listeners; the badge
// only needs getServerState(), so mock the whole module with just that.
vi.mock('#lib/stores/llamaServer.svelte.ts', () => ({
	getServerState: vi.fn()
}));
vi.mock('#lib/stores/modelInView.svelte.ts', () => ({
	getModelInView: vi.fn()
}));
vi.mock('#lib/stores/settingsNav.svelte.ts', () => ({
	openSettings: vi.fn()
}));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		getLiveSettings: vi.fn()
	})
);

function mockState(state: Partial<ServerState> & Pick<ServerState, 'status'>) {
	vi.mocked(getServerState).mockReturnValue({ port: 8765, ...state });
}

function mockView(view: ModelInView) {
	vi.mocked(getModelInView).mockReturnValue(view);
}

function badge(): HTMLElement {
	return document.querySelector('.status-badge') as HTMLElement;
}

const gpuBox = { baseUrl: 'http://gpu-box:8080', modelId: 'qwen3.8-27b' };

beforeEach(() => {
	vi.mocked(openSettings).mockClear();
	const s = getSettings();
	vi.mocked(getLiveSettings).mockReturnValue({
		...s,
		activeLocalModelFilename: 'Qwen3.5-9B-Q4_K_M.gguf'
	} as AppSettings);
	mockView({ kind: 'settings' });
});

describe('ServerStatusBadge', () => {
	it('names the local model when ready', () => {
		mockState({ status: 'ready' });
		render(ServerStatusBadge);
		screen.getByText('Ready · qwen3.5-9b');
		expect(badge().getAttribute('data-status')).toBe('ready');
		expect(badge().title).toContain('Click to open Settings → Inference.');
	});

	it('names the model the server was started with, not the one Settings names', () => {
		mockState({
			status: 'ready',
			localModelPath: '/data/models/Qwen3.6-35B-A3B-UD-IQ4_NL.gguf'
		});
		render(ServerStatusBadge);
		screen.getByText('Ready · qwen3.6-35b-a3b-ud');
	});

	it('names how the model reasons once it is working', () => {
		const settings = getLiveSettings();
		const ready = statusBadge(
			{ kind: 'settings' },
			{ port: 8765, status: 'ready' },
			settings,
			'max'
		);
		expect(ready.label).toBe('Ready · qwen3.5-9b · think: max');
		expect(ready.title).toContain('Reasoning: max');
		const starting = statusBadge(
			{ kind: 'settings' },
			{ port: 8765, status: 'starting' },
			settings,
			'max'
		);
		expect(starting.label).toBe('Starting · qwen3.5-9b…');
		// A job may choose its own, so its model is named without it.
		const job = statusBadge(
			{ kind: 'override', backend: gpuBox },
			{ port: 8765, status: 'ready' },
			settings,
			'max'
		);
		expect(job.label).not.toContain('think');
	});

	it('names the local model while starting', () => {
		mockState({ status: 'starting' });
		render(ServerStatusBadge);
		screen.getByText('Starting · qwen3.5-9b…');
		expect(badge().getAttribute('data-status')).toBe('starting');
	});

	it('shows the error message in the error state', () => {
		mockState({ status: 'error', errorMessage: 'model failed to load' });
		render(ServerStatusBadge);
		screen.getByText('Error: model failed to load');
		expect(badge().getAttribute('data-status')).toBe('error');
		expect(badge().title).toContain('qwen3.5-9b');
		expect(badge().title).toContain('Click to open logs.');
	});

	it('shows the remote label when Settings is remote', () => {
		mockState({ status: 'remote', remoteLabel: 'big-model @ api.example.com' });
		render(ServerStatusBadge);
		screen.getByText('Remote · big-model @ api.example.com');
		expect(badge().getAttribute('data-status')).toBe('remote');
		expect(badge().title).toContain('Settings → Inference');
	});

	it('names the model when stopped', () => {
		mockState({ status: 'stopped' });
		render(ServerStatusBadge);
		screen.getByText('Stopped · qwen3.5-9b');
	});

	it('names no model on the Code tab', () => {
		mockState({ status: 'ready' });
		mockView({ kind: 'server' });
		render(ServerStatusBadge);
		screen.getByText('Ready');
		expect(badge().getAttribute('data-status')).toBe('ready');
		expect(badge().title).toContain('qwen3.5-9b');
		expect(badge().title).toContain('Each Code session shows its own model');
	});

	it('keeps the state and error on the Code tab', () => {
		mockState({ status: 'starting' });
		mockView({ kind: 'server' });
		const { unmount } = render(ServerStatusBadge);
		screen.getByText('Starting…');
		unmount();

		mockState({ status: 'error', errorMessage: 'model failed to load' });
		render(ServerStatusBadge);
		screen.getByText('Error: model failed to load');
		screen.getByText('View logs');
	});

	it('drops the remote model name on the Code tab', () => {
		mockState({ status: 'remote', remoteLabel: 'qwen3.8-27b @ gpu-box:8080' });
		mockView({ kind: 'server' });
		render(ServerStatusBadge);
		screen.getByText('Remote');
		expect(badge().title).toContain('qwen3.8-27b @ gpu-box:8080');
	});

	it("shows a job's own model", () => {
		mockState({ status: 'ready' });
		mockView({ kind: 'override', backend: gpuBox });
		render(ServerStatusBadge);
		screen.getByText('qwen3.8-27b · gpu-box:8080');
		expect(badge().title).toMatch(/^This job's own model, not Settings → Inference/);
	});

	it('is a button that opens Settings → Inference on click', async () => {
		mockState({ status: 'ready' });
		const onOpenLogs = vi.fn();
		render(ServerStatusBadge, { props: { onOpenLogs } });
		await fireEvent.click(screen.getByRole('button'));
		expect(openSettings).toHaveBeenCalledWith('inference');
		expect(onOpenLogs).not.toHaveBeenCalled();
	});

	it('opens the log viewer on click in the error state', async () => {
		mockState({ status: 'error', errorMessage: 'boom' });
		const onOpenLogs = vi.fn();
		render(ServerStatusBadge, { props: { onOpenLogs } });
		await fireEvent.click(screen.getByRole('button'));
		expect(onOpenLogs).toHaveBeenCalledTimes(1);
		expect(openSettings).not.toHaveBeenCalled();
	});

	it('shows the View logs affordance only in the error state', () => {
		mockState({ status: 'error', errorMessage: 'boom' });
		render(ServerStatusBadge);
		screen.getByText('View logs');
	});

	it('shows a missing remote model as an error that opens Settings → Inference', async () => {
		mockState({
			status: 'remote',
			remoteLabel: 'qwen3.8-27b @ gpu-box:8080',
			remoteProblem: { kind: 'missing', modelId: 'qwen3.8-27b' }
		});
		const onOpenLogs = vi.fn();
		render(ServerStatusBadge, { props: { onOpenLogs } });
		screen.getByText('Model not found · qwen3.8-27b @ gpu-box:8080');
		expect(badge().getAttribute('data-status')).toBe('error');
		expect(badge().title).toContain('no longer lists qwen3.8-27b');
		expect(screen.queryByText('View logs')).toBeNull();
		await fireEvent.click(screen.getByRole('button'));
		expect(openSettings).toHaveBeenCalledWith('inference');
		expect(onOpenLogs).not.toHaveBeenCalled();
	});

	it('tells an unreachable remote server apart from a missing model', async () => {
		mockState({
			status: 'remote',
			remoteLabel: 'qwen3.8-27b @ gpu-box:8080',
			remoteProblem: { kind: 'unreachable', error: 'connection refused' }
		});
		render(ServerStatusBadge);
		screen.getByText('Unreachable · qwen3.8-27b @ gpu-box:8080');
		expect(badge().getAttribute('data-status')).toBe('error');
		expect(badge().title).toContain('connection refused');
		await fireEvent.click(screen.getByRole('button'));
		expect(openSettings).toHaveBeenCalledWith('inference');
	});

	it('announces status changes politely', () => {
		mockState({ status: 'starting' });
		render(ServerStatusBadge);
		expect(document.querySelector('.label')?.getAttribute('aria-live')).toBe('polite');
	});
});
