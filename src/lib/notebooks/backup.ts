/**
 * Back up every notebook to one zip, and restore from one (Settings →
 * Notebooks). The work is in Rust (`notebook_files::backup`); this picks
 * the file and words the outcome. In a browser (Remote control) the backup
 * downloads, and a restore uploads the file first (`owner/host_rpc.rs`).
 */
import { invoke } from '@tauri-apps/api/core';
import { open, save } from '@tauri-apps/plugin-dialog';
import type { NotebookBackupCounts } from '#lib/ipc/gen/NotebookBackupCounts.ts';
import type { NotebookBackupInfo } from '#lib/ipc/gen/NotebookBackupInfo.ts';
import type { NotebookRestoreMode } from '#lib/ipc/gen/NotebookRestoreMode.ts';
import type { NotebookRestoreResult } from '#lib/ipc/gen/NotebookRestoreResult.ts';
import { pickBrowserFiles, stageFile } from '#lib/ipc/upload.ts';
import { callRpc } from '#lib/ipc/transport.ts';
import { downloadUrl, hasSaveDialog } from '#lib/utils/download.ts';
import { plural } from '#lib/utils/format.ts';

export type { NotebookBackupInfo, NotebookRestoreMode, NotebookRestoreResult };

const FILTERS = [{ name: 'Notebook backup', extensions: ['zip'] }];

/** `haruspex-notebooks-2026-11-24.zip` for a backup made on that day. */
export function backupFileName(now: Date = new Date()): string {
	const p = (n: number) => String(n).padStart(2, '0');
	return `haruspex-notebooks-${now.getFullYear()}-${p(now.getMonth() + 1)}-${p(now.getDate())}.zip`;
}

/**
 * Ask where, then write the backup. Null when the dialog was cancelled. In a
 * browser the computer Haruspex runs on writes it and the browser downloads it.
 */
export async function backUpNotebooks(): Promise<NotebookBackupCounts | null> {
	if (!hasSaveDialog()) {
		const { id, counts } = await callRpc<{ id: string; counts: NotebookBackupCounts }>(
			'notebook_backup_stage'
		);
		downloadUrl(`/api/v1/media/staged/${encodeURIComponent(id)}`, backupFileName());
		return counts;
	}
	const path = await save({ defaultPath: backupFileName(), filters: FILTERS });
	if (!path) return null;
	return invoke<NotebookBackupCounts>('notebook_backup_create', { path });
}

export function describeCounts(c: NotebookBackupCounts): string {
	const files = c.files ? `, ${plural(c.files, 'file')}` : '';
	return `${plural(c.notebooks, 'notebook')}, ${plural(c.cards, 'card')}${files}`;
}

/**
 * A backup to restore: a path on this computer, or in a browser the id of
 * the uploaded file.
 */
export type PickedBackup = { path?: string; upload?: string; info: NotebookBackupInfo };

/** Ask for a backup file and read what's in it. */
export async function pickBackup(): Promise<PickedBackup | null> {
	if (!hasSaveDialog()) {
		const [file] = await pickBrowserFiles({ accept: '.zip,application/zip' });
		if (!file) return null;
		const upload = await stageFile(file);
		const info = await callRpc<NotebookBackupInfo>('notebook_backup_inspect_upload', { upload });
		return { upload, info };
	}
	const picked = await open({ multiple: false, filters: FILTERS });
	if (!picked || Array.isArray(picked)) return null;
	const info = await invoke<NotebookBackupInfo>('notebook_backup_inspect', { path: picked });
	return { path: picked, info };
}

export function restoreBackup(
	picked: PickedBackup,
	mode: NotebookRestoreMode
): Promise<NotebookRestoreResult> {
	if (picked.upload) {
		return callRpc<NotebookRestoreResult>('notebook_backup_restore_upload', {
			upload: picked.upload,
			mode
		});
	}
	return invoke<NotebookRestoreResult>('notebook_backup_restore', { path: picked.path, mode });
}

/** One sentence on what a restore did. */
export function describeRestore(r: NotebookRestoreResult): string {
	const c = r.counts;
	const parts: string[] = [];
	if (c.added) parts.push(`added ${plural(c.added, 'notebook')}`);
	if (c.replaced) parts.push(`replaced ${c.replaced}`);
	if (c.skipped) parts.push(`left ${c.skipped} already here as they were`);
	if (c.trashed) parts.push(`moved ${c.trashed} not in the backup to Trash`);
	let text = parts.length ? `Restored: ${parts.join(', ')}.` : 'Nothing to restore.';
	if (r.missing_files) {
		text += ` ${plural(r.missing_files, 'file')} couldn't be restored.`;
	}
	return text;
}
