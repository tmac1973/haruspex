import { afterEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import type { AppUpdateProgress } from '#lib/ipc/gen/AppUpdateProgress.ts';

const rpcMock = vi.hoisted(() => ({
	app_update_check: vi.fn(),
	app_update_install: vi.fn(),
	app_update_package_manager: vi.fn().mockResolvedValue(null)
}));
vi.mock('#lib/ipc/rpc.ts', () => ({ rpc: rpcMock }));

const updatesMock = vi.hoisted(() => ({ checkForUpdate: vi.fn() }));
vi.mock('#lib/updates.ts', async (orig) => ({
	...(await orig<typeof import('#lib/updates.ts')>()),
	checkForUpdate: updatesMock.checkForUpdate
}));

import AppUpdateBadge from './AppUpdateBadge.svelte';

const RELEASE = {
	version: '0.3.0',
	url: 'https://github.com/tmac1973/haruspex/releases/tag/v0.3.0'
};

afterEach(() => {
	rpcMock.app_update_check.mockReset();
	rpcMock.app_update_install.mockReset();
	rpcMock.app_update_package_manager.mockReset().mockResolvedValue(null);
	updatesMock.checkForUpdate.mockReset();
	vi.spyOn(console, 'warn').mockRestore();
	vi.spyOn(console, 'error').mockRestore();
});

describe('AppUpdateBadge', () => {
	it('shows nothing when no newer release is out, and does not ask the updater', async () => {
		updatesMock.checkForUpdate.mockResolvedValue(null);
		const { container } = render(AppUpdateBadge, { currentVersion: '0.3.0' });
		await vi.waitFor(() => expect(updatesMock.checkForUpdate).toHaveBeenCalled());
		expect(container.textContent?.trim()).toBe('');
		expect(rpcMock.app_update_check).not.toHaveBeenCalled();
	});

	it('links to the release when this install cannot update itself', async () => {
		updatesMock.checkForUpdate.mockResolvedValue(RELEASE);
		rpcMock.app_update_check.mockResolvedValue(null);
		render(AppUpdateBadge, { currentVersion: '0.2.28' });
		const link = await screen.findByRole('link', { name: 'New version available' });
		expect(link.getAttribute('href')).toBe(RELEASE.url);
	});

	it('names the package manager instead of linking when one updates this install', async () => {
		updatesMock.checkForUpdate.mockResolvedValue(RELEASE);
		rpcMock.app_update_package_manager.mockResolvedValue('pacman');
		render(AppUpdateBadge, { currentVersion: '0.2.28' });
		const notice = await screen.findByText('Version 0.3.0 is out');
		expect(notice.getAttribute('title')).toBe('Update with pacman');
		expect(screen.queryByRole('link')).toBeNull();
		expect(screen.queryByRole('button')).toBeNull();
		expect(rpcMock.app_update_check).not.toHaveBeenCalled();
	});

	it('keeps the link when the package manager check fails', async () => {
		vi.spyOn(console, 'warn').mockImplementation(() => {});
		updatesMock.checkForUpdate.mockResolvedValue(RELEASE);
		rpcMock.app_update_package_manager.mockRejectedValue('no command');
		rpcMock.app_update_check.mockResolvedValue(null);
		render(AppUpdateBadge, { currentVersion: '0.2.28' });
		await screen.findByRole('link', { name: 'New version available' });
	});

	it('links to the release when the updater check fails', async () => {
		vi.spyOn(console, 'warn').mockImplementation(() => {});
		updatesMock.checkForUpdate.mockResolvedValue(RELEASE);
		rpcMock.app_update_check.mockRejectedValue('no latest.json');
		render(AppUpdateBadge, { currentVersion: '0.2.28' });
		await screen.findByRole('link', { name: 'New version available' });
	});

	it('installs after the user confirms, showing progress', async () => {
		updatesMock.checkForUpdate.mockResolvedValue(RELEASE);
		rpcMock.app_update_check.mockResolvedValue({ version: '0.3.0' });
		let report: (p: AppUpdateProgress) => void = () => {};
		rpcMock.app_update_install.mockImplementation((onEvent: (p: AppUpdateProgress) => void) => {
			report = onEvent;
			return new Promise(() => {});
		});
		render(AppUpdateBadge, { currentVersion: '0.2.28' });

		await fireEvent.click(await screen.findByRole('button', { name: 'Update to 0.3.0' }));
		expect(rpcMock.app_update_install).not.toHaveBeenCalled();
		await fireEvent.click(screen.getByRole('button', { name: 'Update and restart' }));
		expect(rpcMock.app_update_install).toHaveBeenCalledTimes(1);

		report({ downloaded: 50, total: 200, installing: false });
		await screen.findByRole('button', { name: 'Downloading 25%' });
		report({ downloaded: 200, total: 200, installing: true });
		const button = await screen.findByRole('button', { name: 'Installing…' });
		expect((button as HTMLButtonElement).disabled).toBe(true);
	});

	it('falls back to the release link when the install fails', async () => {
		vi.spyOn(console, 'error').mockImplementation(() => {});
		updatesMock.checkForUpdate.mockResolvedValue(RELEASE);
		rpcMock.app_update_check.mockResolvedValue({ version: '0.3.0' });
		rpcMock.app_update_install.mockRejectedValue('signature mismatch');
		render(AppUpdateBadge, { currentVersion: '0.2.28' });

		await fireEvent.click(await screen.findByRole('button', { name: 'Update to 0.3.0' }));
		await fireEvent.click(screen.getByRole('button', { name: 'Update and restart' }));
		const link = await screen.findByRole('link', { name: 'Update failed' });
		expect(link.getAttribute('href')).toBe(RELEASE.url);
		expect(link.getAttribute('title')).toContain('signature mismatch');
	});
});
