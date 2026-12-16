import { afterEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import type { HostFolderListing } from '#lib/ipc/gen/HostFolderListing.ts';

const rpcMock = vi.hoisted(() => ({ host_folder_list: vi.fn(), host_folder_create: vi.fn() }));
vi.mock('#lib/ipc/rpc.ts', () => ({ rpc: rpcMock }));

import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { finishHostPicker, pickFolder } from '#lib/ipc/pickFolder.svelte.ts';
import HostFolderPickerModal from './HostFolderPickerModal.svelte';

const TREE: Record<string, string[]> = {
	'/home/me': ['code', 'notes'],
	'/home/me/code': ['app'],
	'/home': ['me']
};

function listing(path: string): HostFolderListing {
	const parent = path === '/' ? null : path.slice(0, path.lastIndexOf('/')) || '/';
	return { path, parent, folders: TREE[path] ?? [], truncated: false, roots: ['/home/me', '/'] };
}

rpcMock.host_folder_list.mockImplementation(
	async ({ path, showHidden }: { path?: string; showHidden?: boolean }) => {
		const p = path ?? '/home/me';
		if (!(p in TREE)) throw new Error(`Can't open '${p}'`);
		const l = listing(p);
		return showHidden && p === '/home/me' ? { ...l, folders: ['.config', ...l.folders] } : l;
	}
);

rpcMock.host_folder_create.mockImplementation(
	async ({ parent, name }: { parent: string; name: string }) => {
		if (TREE[parent].includes(name)) throw new Error(`'${name}' is already there.`);
		TREE[parent].push(name);
		TREE[`${parent}/${name}`] = [];
		return `${parent}/${name}`;
	}
);

afterEach(() => {
	finishHostPicker(null);
	__setTransportRuntimeForTest(null);
	rpcMock.host_folder_list.mockClear();
	rpcMock.host_folder_create.mockClear();
});

function openPicker(opts: Parameters<typeof pickFolder>[0] = {}) {
	__setTransportRuntimeForTest('browser');
	render(HostFolderPickerModal);
	return pickFolder(opts);
}

describe('HostFolderPickerModal', () => {
	it('renders nothing until a folder is asked for', () => {
		render(HostFolderPickerModal);
		expect(screen.queryByRole('dialog')).toBeNull();
	});

	it('starts at home, walks into a folder and chooses it', async () => {
		const picked = openPicker({ title: 'Choose a project' });
		expect(await screen.findByRole('heading', { name: 'Choose a project' })).toBeTruthy();
		await fireEvent.click(await screen.findByRole('button', { name: 'code' }));
		expect(await screen.findByRole('button', { name: 'app' })).toBeTruthy();
		expect(rpcMock.host_folder_list).toHaveBeenLastCalledWith({
			path: '/home/me/code',
			showHidden: false
		});
		await fireEvent.click(screen.getByRole('button', { name: /Choose this folder/ }));
		await expect(picked).resolves.toBe('/home/me/code');
	});

	it('goes up a folder and to a typed path', async () => {
		const picked = openPicker({ defaultPath: '/home/me/code' });
		await screen.findByRole('button', { name: 'app' });
		await fireEvent.click(screen.getByRole('button', { name: 'Up one folder' }));
		await screen.findByRole('button', { name: 'notes' });
		const input = screen.getByRole('textbox', { name: 'Folder path' });
		await fireEvent.input(input, { target: { value: '/home' } });
		await fireEvent.submit(input.closest('form')!);
		await screen.findByRole('button', { name: 'me' });
		await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
		await expect(picked).resolves.toBeNull();
	});

	it('shows hidden folders in the folder it is in when asked', async () => {
		void openPicker({ defaultPath: '/home/me/code' });
		await screen.findByRole('button', { name: 'app' });
		await fireEvent.click(screen.getByRole('button', { name: 'Up one folder' }));
		await screen.findByRole('button', { name: 'notes' });
		await fireEvent.click(screen.getByRole('checkbox', { name: 'Hidden folders' }));
		expect(await screen.findByRole('button', { name: '.config' })).toBeTruthy();
		expect(rpcMock.host_folder_list).toHaveBeenLastCalledWith({
			path: '/home/me',
			showHidden: true
		});
		expect(
			(screen.getByRole('checkbox', { name: 'Hidden folders' }) as HTMLInputElement).checked
		).toBe(true);
	});

	it('makes a new folder, opens it and chooses it', async () => {
		const picked = openPicker();
		await screen.findByRole('button', { name: 'code' });
		await fireEvent.click(screen.getByRole('button', { name: 'New folder' }));
		const name = await screen.findByRole('textbox', { name: 'New folder name' });
		await fireEvent.input(name, { target: { value: 'notes' } });
		await fireEvent.submit(name.closest('form')!);
		expect((await screen.findByRole('alert')).textContent).toContain('already there');

		await fireEvent.input(name, { target: { value: 'fresh' } });
		await fireEvent.submit(name.closest('form')!);
		expect(rpcMock.host_folder_create).toHaveBeenLastCalledWith({
			parent: '/home/me',
			name: 'fresh'
		});
		expect(await screen.findByText('No folders here.')).toBeTruthy();
		expect(screen.queryByRole('textbox', { name: 'New folder name' })).toBeNull();
		await fireEvent.click(screen.getByRole('button', { name: /Choose this folder/ }));
		await expect(picked).resolves.toBe('/home/me/fresh');
	});

	it('closes the new folder field on Escape and keeps the picker open', async () => {
		void openPicker();
		await screen.findByRole('button', { name: 'code' });
		await fireEvent.click(screen.getByRole('button', { name: 'New folder' }));
		const name = await screen.findByRole('textbox', { name: 'New folder name' });
		await fireEvent.keyDown(name, { key: 'Escape' });
		expect(screen.queryByRole('textbox', { name: 'New folder name' })).toBeNull();
		expect(screen.getByRole('dialog')).toBeTruthy();
		expect(rpcMock.host_folder_create).not.toHaveBeenCalled();
	});

	it('falls back to home when the start folder is gone, and shows a bad typed path', async () => {
		void openPicker({ defaultPath: '/gone' });
		await screen.findByRole('button', { name: 'code' });
		const input = screen.getByRole('textbox', { name: 'Folder path' });
		await fireEvent.input(input, { target: { value: '/nope' } });
		await fireEvent.submit(input.closest('form')!);
		expect((await screen.findByRole('alert')).textContent).toContain("Can't open '/nope'");
	});
});
