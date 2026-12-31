import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import type { CodeFolderListing } from '#lib/ipc/gen/CodeFolderListing.ts';

const dl = vi.hoisted(() => ({ downloadUrl: vi.fn() }));
vi.mock('#lib/utils/download.ts', async (orig) => ({
	...(await orig<typeof import('#lib/utils/download.ts')>()),
	...dl
}));

import SessionFilesModal from './SessionFilesModal.svelte';
import { getPendingEdit } from '#lib/stores/fileEditor.svelte.ts';

const TREE: Record<string, Omit<CodeFolderListing, 'path' | 'truncated'>> = {
	'': { folders: ['src'], files: [{ name: 'README.md', size: 2048 }] },
	src: { folders: ['lib'], files: [{ name: 'logo.png', size: 10 }] },
	'src/lib': { folders: [], files: [] }
};

const list = vi.fn(async (path: string, showHidden: boolean): Promise<CodeFolderListing> => {
	if (!(path in TREE)) throw new Error(`There is no folder '${path}' here.`);
	const { folders, files } = TREE[path];
	return { path, folders: showHidden ? ['.git', ...folders] : folders, files, truncated: false };
});
const readFile = vi.fn(async (path: string) => {
	if (path.endsWith('.png')) throw new Error('stream did not contain valid UTF-8');
	return { content: '# Game', truncated: false };
});

beforeEach(() => {
	getPendingEdit()?.finish({ saved: [] });
	vi.clearAllMocks();
});

async function open() {
	const onclose = vi.fn();
	render(SessionFilesModal, {
		session: { root: '/srv/ann/game', readFile },
		files: { list, downloadUrl: (path: string) => `/dl?path=${path}` },
		onclose
	});
	await screen.findByRole('button', { name: 'src' });
	return onclose;
}

const click = (name: string | RegExp) => fireEvent.click(screen.getByRole('button', { name }));

describe('SessionFilesModal', () => {
	it('walks the folder and stops at the session’s own', async () => {
		await open();
		screen.getByRole('heading', { name: 'game' });
		screen.getByText('2.0 KB');
		const up = screen.getByRole<HTMLButtonElement>('button', { name: 'Up one folder' });
		expect(up.disabled).toBe(true);

		await click('src');
		await screen.findByRole('button', { name: 'lib' });
		await click('lib');
		await screen.findByText('Nothing here.');
		expect(list).toHaveBeenLastCalledWith('src/lib', false);
		await click('Up one folder');
		await screen.findByRole('button', { name: 'logo.png' });
		await click('Up one folder');
		await screen.findByRole('button', { name: 'README.md' });
		expect(list).toHaveBeenLastCalledWith('', false);

		await fireEvent.click(screen.getByRole('checkbox', { name: 'Hidden files' }));
		await screen.findByRole('button', { name: '.git' });
	});

	it('opens a text file to read, and says so when it can’t', async () => {
		await open();
		await click('README.md');
		await vi.waitFor(() => expect(getPendingEdit()).not.toBeNull());
		expect(getPendingEdit()).toMatchObject({ files: ['README.md'], readOnly: true });
		getPendingEdit()?.finish({ saved: [] });

		await click('src');
		await screen.findByRole('button', { name: 'logo.png' });
		vi.spyOn(console, 'warn').mockImplementation(() => {});
		await click('logo.png');
		expect((await screen.findByRole('alert')).textContent).toBe(
			"logo.png can't be shown here. Download it instead."
		);
		expect(getPendingEdit()).toBeNull();
	});

	it('downloads a file, a folder and the folder it is in', async () => {
		const onclose = await open();
		await click('Download README.md');
		expect(dl.downloadUrl).toHaveBeenLastCalledWith('/dl?path=README.md', 'README.md');
		await click('Download src as a zip');
		expect(dl.downloadUrl).toHaveBeenLastCalledWith('/dl?path=src', 'src.zip');
		await click(/^Download this folder/);
		expect(dl.downloadUrl).toHaveBeenLastCalledWith('/dl?path=', 'game.zip');
		await click('src');
		await screen.findByRole('button', { name: 'lib' });
		await click(/^Download this folder/);
		expect(dl.downloadUrl).toHaveBeenLastCalledWith('/dl?path=src', 'src.zip');
		expect(onclose).not.toHaveBeenCalled();
	});
});
