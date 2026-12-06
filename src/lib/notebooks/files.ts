/**
 * Getting files into a notebook: picked in a dialog or dropped, kept in the
 * notebook file store, and added as an image card (pictures) or an
 * attachment card (anything else).
 */
import { invoke } from '@tauri-apps/api/core';
import { open, save } from '@tauri-apps/plugin-dialog';
import { downloadBytes, downloadUrl, hasSaveDialog } from '#lib/utils/download.ts';
import { pickBrowserFiles, uploadFile } from '#lib/ipc/upload.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import type { NotebookBackend } from '#lib/notebooks/backend.svelte.ts';
import * as api from '#lib/notebooks/api.ts';
import type { NotebookCard, NotebookFile, NotebookSource } from '#lib/notebooks/api.ts';
import { addCard } from '#lib/stores/notebooks.svelte.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import { errMessage } from '#lib/utils/error.ts';

/** A file card's `meta`. */
export type FileMeta = NotebookFile;

export function fileMeta(card: NotebookCard): FileMeta | null {
	const m = api.parseMeta<Partial<FileMeta>>(card.meta);
	return typeof m.hash === 'string' && typeof m.name === 'string'
		? { hash: m.hash, name: m.name, mime: m.mime ?? 'application/octet-stream', size: m.size ?? 0 }
		: null;
}

/** Which card a stored file becomes. */
export function kindFor(file: NotebookFile): 'image' | 'attachment' {
	return /^image\/(png|jpe?g|gif|webp|bmp|avif|svg\+xml)$/.test(file.mime) ? 'image' : 'attachment';
}

export function formatSize(bytes: number): string {
	if (bytes < 1024) return `${bytes} B`;
	if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
	return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

/** Keep a file: one at a path on this computer, or one a browser picked. */
export function keepFile(from: string | File): Promise<NotebookFile> {
	return typeof from === 'string'
		? api.storeFilePath(from)
		: uploadFile<NotebookFile>('notebook-file', from);
}

/** Keep each file (a path, or a browser's file) and add it as a card, in order, after `after`. */
export async function addFilesAsCards(
	paths: (string | File)[],
	after: string | null,
	source: NotebookSource = api.USER_SOURCE,
	only?: 'image' | 'attachment'
): Promise<void> {
	let prev = after;
	for (const path of paths) {
		try {
			const file = await keepFile(path);
			const added = await addCard(
				{
					kind: only ?? kindFor(file),
					title: file.name.replace(/\.[^.]+$/, ''),
					body: '',
					meta: JSON.stringify(file),
					rows: null
				},
				prev,
				source
			);
			if (added) prev = added.id;
		} catch (e) {
			showToast(errMessage(e), { kind: 'error' });
		}
	}
}

/** "+ Add card → Picture… / File…": pick files and add them. */
export async function pickFilesAsCards(kind: 'image' | 'attachment', after: string | null) {
	if (!isTauriRuntime()) {
		const files = await pickBrowserFiles({
			multiple: true,
			accept: kind === 'image' ? 'image/*' : undefined
		});
		if (files.length > 0) await addFilesAsCards(files, after, api.USER_SOURCE, kind);
		return;
	}
	const picked = await open({
		multiple: true,
		filters:
			kind === 'image'
				? [
						{
							name: 'Pictures',
							extensions: ['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'avif', 'svg']
						}
					]
				: undefined
	});
	if (!picked) return;
	const paths = Array.isArray(picked) ? picked : [picked];
	await addFilesAsCards(paths, after, api.USER_SOURCE, kind);
}

/** "Save a copy…" for a kept file (another computer's: its bytes, up to 25 MB). */
export async function saveFileCopy(file: FileMeta, be?: NotebookBackend): Promise<void> {
	if (!hasSaveDialog()) {
		try {
			if (be && be.kind !== 'local') {
				downloadBytes(await be.fileBytes(file.hash), file.name, file.mime);
			} else {
				downloadUrl(api.fileUrl(file.hash), file.name);
			}
		} catch (e) {
			showToast(errMessage(e), { kind: 'error' });
		}
		return;
	}
	const path = await save({ defaultPath: file.name });
	if (!path) return;
	try {
		if (be && be.kind !== 'local') {
			const bytes = await be.fileBytes(file.hash);
			await invoke('notebook_export_bytes', bytes, {
				headers: { 'x-path': encodeURIComponent(path) }
			});
		} else {
			await api.saveFileAs(file.hash, path);
		}
		showToast('Saved.', { kind: 'success' });
	} catch (e) {
		showToast(errMessage(e), { kind: 'error' });
	}
}

/** "Open" a kept file in the app the system uses for it. */
export async function openFileCard(file: FileMeta): Promise<void> {
	try {
		await api.openFile(file.hash, file.name);
	} catch (e) {
		showToast(errMessage(e), { kind: 'error' });
	}
}
