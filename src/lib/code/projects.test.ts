import { beforeEach, describe, expect, it, vi } from 'vitest';

const env = vi.hoisted(() => ({ tauri: true, picked: null as string | null }));
const pickFolder = vi.hoisted(() => vi.fn(async () => env.picked));
vi.mock('#lib/ipc/pickFolder.svelte.ts', () => ({ pickFolder }));
vi.mock('#lib/ipc/transport.ts', () => ({ isTauriRuntime: () => env.tauri }));
const db = vi.hoisted(() => ({
	folderExists: vi.fn(async () => true),
	resolveCodeFolder: vi.fn(async (root: string) => ({ root, wslDistro: null as string | null }))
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

import { chooseProjectsFolder, projectPath, projectsFolder } from './projects.ts';

beforeEach(() => {
	vi.clearAllMocks();
	env.tauri = true;
	env.picked = null;
	settings.values = { codeProjectsFolder: '', codeProjectsWslDistro: '' };
	db.folderExists.mockResolvedValue(true);
});

describe('projectPath', () => {
	it('joins as the folder is spelled', () => {
		expect(projectPath({ root: '/home/me/projects/', wslDistro: null }, ' game ')).toBe(
			'/home/me/projects/game'
		);
		expect(projectPath({ root: 'C:\\code', wslDistro: null }, 'game')).toBe('C:\\code\\game');
		expect(projectPath({ root: '/home/me', wslDistro: 'Ubuntu' }, 'game')).toBe('/home/me/game');
		expect(projectPath({ root: '/', wslDistro: null }, 'game')).toBe('/game');
	});
});

describe('chooseProjectsFolder', () => {
	it('saves the pick, split into distro and path', async () => {
		env.picked = '\\\\wsl.localhost\\Ubuntu\\home\\me\\code';
		db.resolveCodeFolder.mockResolvedValueOnce({ root: '/home/me/code', wslDistro: 'Ubuntu' });
		expect(await chooseProjectsFolder()).toEqual({ root: '/home/me/code', wslDistro: 'Ubuntu' });
		expect(db.folderExists).toHaveBeenCalledWith('/home/me/code', 'Ubuntu');
		expect(settings.updateSettings).toHaveBeenCalledWith({
			codeProjectsFolder: '/home/me/code',
			codeProjectsWslDistro: 'Ubuntu'
		});
	});

	it('starts from the one that is set, and changes nothing on Cancel', async () => {
		settings.values = { codeProjectsFolder: '/home/me/code', codeProjectsWslDistro: 'Ubuntu' };
		expect(projectsFolder()).toEqual({ root: '/home/me/code', wslDistro: 'Ubuntu' });
		expect(await chooseProjectsFolder()).toBeNull();
		expect(pickFolder).toHaveBeenCalledWith({
			title: 'Choose your projects folder',
			defaultPath: '\\\\wsl.localhost\\Ubuntu\\home\\me\\code'
		});
		expect(settings.updateSettings).not.toHaveBeenCalled();
	});

	it("takes a browser's pick as it is", async () => {
		env.tauri = false;
		env.picked = '/srv/haruspex/me';
		expect(await chooseProjectsFolder()).toEqual({ root: '/srv/haruspex/me', wslDistro: null });
		expect(db.resolveCodeFolder).not.toHaveBeenCalled();
	});

	it('refuses a folder that is gone', async () => {
		env.picked = '/gone';
		db.folderExists.mockResolvedValue(false);
		await expect(chooseProjectsFolder()).rejects.toThrow('There is no folder /gone.');
		expect(settings.updateSettings).not.toHaveBeenCalled();
	});
});
