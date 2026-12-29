import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';

const pickFolder = vi.hoisted(() => vi.fn(async (): Promise<string | null> => null));
vi.mock('#lib/ipc/pickFolder.svelte.ts', () => ({ pickFolder }));
vi.mock('#lib/ipc/transport.ts', () => ({ isTauriRuntime: () => true }));
const db = vi.hoisted(() => ({
	folderExists: vi.fn(async (): Promise<boolean> => true),
	resolveCodeFolder: vi.fn(async (root: string, wslDistro: string | null) => ({ root, wslDistro })),
	wslDistros: vi.fn(async () => ['Ubuntu'])
}));
vi.mock('#lib/code/db.ts', () => db);
const settings = vi.hoisted(() => ({
	values: { codeProjectsFolder: '', codeProjectsWslDistro: '' },
	updateSettings: vi.fn()
}));
vi.mock('#lib/stores/settings.ts', () => ({
	getSettings: () => settings.values,
	updateSettings: settings.updateSettings
}));

import ProjectsFolderSetting from './ProjectsFolderSetting.svelte';

function show(userAgent: string): void {
	vi.stubGlobal('navigator', { ...navigator, userAgent });
	render(ProjectsFolderSetting);
}

beforeEach(() => {
	vi.clearAllMocks();
	settings.values = { codeProjectsFolder: '', codeProjectsWslDistro: '' };
	db.folderExists.mockResolvedValue(true);
});
afterEach(() => vi.unstubAllGlobals());

describe('ProjectsFolderSetting', () => {
	it('chooses a folder, then clears it', async () => {
		show('X11; Linux');
		pickFolder.mockResolvedValueOnce('/home/me/projects');
		await fireEvent.click(screen.getByRole('button', { name: 'Choose folder…' }));
		await screen.findByText('/home/me/projects');
		expect(settings.updateSettings).toHaveBeenLastCalledWith({
			codeProjectsFolder: '/home/me/projects',
			codeProjectsWslDistro: ''
		});
		await fireEvent.click(screen.getByRole('button', { name: 'Clear' }));
		await screen.findByText('None');
		expect(settings.updateSettings).toHaveBeenLastCalledWith({
			codeProjectsFolder: '',
			codeProjectsWslDistro: ''
		});
	});

	it('takes a typed folder in a distro on Windows', async () => {
		show('Windows NT 10.0');
		await screen.findByRole('option', { name: 'Ubuntu' });
		await fireEvent.change(screen.getByLabelText('Projects folder location'), {
			target: { value: 'Ubuntu' }
		});
		expect(settings.updateSettings).not.toHaveBeenCalled();
		db.resolveCodeFolder.mockResolvedValueOnce({ root: '/home/me/code', wslDistro: 'Ubuntu' });
		const input = screen.getByLabelText('Projects folder') as HTMLInputElement;
		await fireEvent.input(input, { target: { value: '~/code' } });
		await fireEvent.change(input);
		await waitFor(() => expect(input.value).toBe('/home/me/code'));
		expect(db.resolveCodeFolder).toHaveBeenCalledWith('~/code', 'Ubuntu');
		expect(settings.updateSettings).toHaveBeenLastCalledWith({
			codeProjectsFolder: '/home/me/code',
			codeProjectsWslDistro: 'Ubuntu'
		});
	});

	it("says so when a typed folder isn't there, and saves nothing", async () => {
		show('Windows NT 10.0');
		db.folderExists.mockResolvedValue(false);
		const input = screen.getByLabelText('Projects folder');
		await fireEvent.input(input, { target: { value: 'C:\\gone' } });
		await fireEvent.change(input);
		expect((await screen.findByRole('alert')).textContent).toContain(
			'There is no folder C:\\gone.'
		);
		expect(settings.updateSettings).not.toHaveBeenCalled();
	});
});
