import { afterEach, describe, expect, it, vi } from 'vitest';

const dialog = vi.hoisted(() => ({ open: vi.fn() }));
vi.mock('@tauri-apps/plugin-dialog', () => dialog);

import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { finishHostPicker, hostPickerRequest, pickFolder } from '#lib/ipc/pickFolder.svelte.ts';

afterEach(() => {
	finishHostPicker(null);
	__setTransportRuntimeForTest(null);
	dialog.open.mockReset();
});

describe('pickFolder', () => {
	it('uses the system dialog in the desktop window', async () => {
		__setTransportRuntimeForTest('tauri');
		dialog.open.mockResolvedValue('/home/me/project');
		await expect(pickFolder({ title: 'Pick', defaultPath: '/home/me' })).resolves.toBe(
			'/home/me/project'
		);
		expect(dialog.open).toHaveBeenCalledWith({
			directory: true,
			multiple: false,
			title: 'Pick',
			defaultPath: '/home/me'
		});
		expect(hostPickerRequest()).toBeNull();
	});

	it('gives null when the dialog is cancelled', async () => {
		__setTransportRuntimeForTest('tauri');
		dialog.open.mockResolvedValue(null);
		await expect(pickFolder()).resolves.toBeNull();
	});

	it('opens the host picker in a browser and resolves with its choice', async () => {
		__setTransportRuntimeForTest('browser');
		const picked = pickFolder({ title: 'Pick', defaultPath: '/srv' });
		expect(hostPickerRequest()).toEqual({ title: 'Pick', defaultPath: '/srv' });
		finishHostPicker('/srv/app');
		await expect(picked).resolves.toBe('/srv/app');
		expect(hostPickerRequest()).toBeNull();
		expect(dialog.open).not.toHaveBeenCalled();
	});

	it('cancels an open browser picker when another is asked for', async () => {
		__setTransportRuntimeForTest('browser');
		const first = pickFolder({ title: 'One' });
		const second = pickFolder({ title: 'Two' });
		await expect(first).resolves.toBeNull();
		expect(hostPickerRequest()?.title).toBe('Two');
		finishHostPicker(null);
		await expect(second).resolves.toBeNull();
	});
});
