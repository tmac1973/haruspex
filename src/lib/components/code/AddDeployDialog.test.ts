import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';

const mocks = vi.hoisted(() => ({
	showToast: vi.fn(),
	updateSettings: vi.fn(),
	rpc: {
		deploy_templates: vi.fn(),
		deploy_folder: vi.fn(),
		deploy_adopt: vi.fn(),
		deploy_provision_start: vi.fn(),
		deploy_provision_retry: vi.fn(),
		deploy_provision_cancel: vi.fn(async () => {})
	}
}));
const { rpc } = mocks;
vi.mock('#lib/stores/appToolchest.svelte.ts', () => ({
	appToolchest: () => ({ state: 'ready', detail: null, checking: false }),
	checkAppToolchest: vi.fn(async () => {}),
	mayConnectAppToolchest: () => true
}));
vi.mock('#lib/ipc/rpc.ts', () => ({ rpc: mocks.rpc }));
vi.mock('#lib/stores/coreEventBridge.svelte.ts', () => ({
	registerCoreEventListener: () => () => {}
}));
vi.mock('#lib/stores/toasts.svelte.ts', () => ({ showToast: mocks.showToast }));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		getSettings: () => ({ codeLastTemplate: '' }),
		updateSettings: mocks.updateSettings
	})
);

import AddDeployDialog from './AddDeployDialog.svelte';
import type { CodeSessionView } from '#lib/code/sessionView.ts';

const FOLDER = {
	repository: true,
	target: null,
	remote: null,
	branch: 'main',
	defaultBranch: 'main',
	branches: ['main']
};
const ended = (over: object) => ({
	outcome: 'done',
	step: null,
	error: null,
	appMade: true,
	root: '/work/site',
	wslDistro: null,
	target: null,
	...over
});

function show() {
	const session = { root: '/work/site', wslDistro: null, addToDraft: vi.fn() };
	const onclose = vi.fn();
	render(AddDeployDialog, { session: session as unknown as CodeSessionView, onclose });
	return { session, onclose };
}
const button = (name: string) => screen.getByRole<HTMLButtonElement>('button', { name });
const ready = (name: string) => waitFor(() => expect(button(name).disabled).toBe(false));

beforeEach(() => {
	vi.clearAllMocks();
	rpc.deploy_templates.mockResolvedValue([
		{ id: 'static', title: 'Static', description: '', supports_empty: true }
	]);
	rpc.deploy_folder.mockResolvedValue(FOLDER);
});

describe('AddDeployDialog', () => {
	it('makes the app and leaves the request in the message box', async () => {
		const { session, onclose } = show();
		expect(button('Connect').disabled).toBe(true);
		await ready('Connect');
		expect(screen.queryByText('Nowhere')?.closest('[hidden]') ?? null).not.toBeNull();
		rpc.deploy_provision_start.mockResolvedValue(ended({}));
		await fireEvent.click(button('Connect'));
		await waitFor(() => expect(onclose).toHaveBeenCalledWith(true));
		expect(rpc.deploy_provision_start.mock.calls[0][0]).toMatchObject({
			app: 'site',
			template: 'static',
			folder: '/work/site',
			branch: 'main'
		});
		expect(rpc.deploy_provision_start.mock.calls[0][0].name).toBeUndefined();
		expect(session.addToDraft).toHaveBeenCalledWith(
			'Prepare this project for App Toolchest and push it to the preview.'
		);
		expect(mocks.updateSettings).toHaveBeenCalledWith({ codeLastTemplate: 'static' });
	});

	it('goes on with one that failed', async () => {
		const { session, onclose } = show();
		await ready('Connect');
		rpc.deploy_provision_start.mockResolvedValue(
			ended({ outcome: 'failed', step: 'connect', error: 'No answer.', root: null })
		);
		await fireEvent.click(button('Connect'));
		const said = (await screen.findByRole('alert')).textContent;
		expect(said).toContain('No answer.');
		expect(said).toContain('The app site was created');
		expect(session.addToDraft).not.toHaveBeenCalled();
		rpc.deploy_provision_retry.mockResolvedValue(ended({}));
		await fireEvent.click(button('Retry'));
		await waitFor(() => expect(onclose).toHaveBeenCalledWith(true));
	});

	it('takes an app over with its code there, or says why not', async () => {
		rpc.deploy_folder.mockResolvedValue({ ...FOLDER, remote: { app: 'notes' } });
		const { session, onclose } = show();
		await fireEvent.click(await screen.findByRole('checkbox'));
		await ready('Connect');
		rpc.deploy_adopt.mockRejectedValueOnce(new Error('Haruspex may not use notes.'));
		await fireEvent.click(button('Connect'));
		expect((await screen.findByRole('alert')).textContent).toContain('may not use notes');
		expect(onclose).not.toHaveBeenCalled();
		rpc.deploy_adopt.mockResolvedValue({ target: null, notice: 'One was missed.' });
		await fireEvent.click(button('Connect'));
		await waitFor(() => expect(onclose).toHaveBeenCalledWith(true));
		expect(mocks.showToast).toHaveBeenCalledWith('One was missed.');
		expect(session.addToDraft).not.toHaveBeenCalled();
	});
});
