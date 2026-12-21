/**
 * Restore a whole backup from the desktop window (Settings → General →
 * Backups). Rust checks the file, stages it and restarts; the
 * restore runs at the next start, before the database opens
 * (`haruspex_services::backup::staged`). After that start the window says
 * once how it went.
 */
import { open } from '@tauri-apps/plugin-dialog';
import type { BackupRestoreOutcome } from '#lib/ipc/gen/BackupRestoreOutcome.ts';
import type { BackupSummary } from '#lib/ipc/gen/BackupSummary.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import { hasSaveDialog } from '#lib/utils/download.ts';
import { formatBytes } from '#lib/utils/format.ts';

export type { BackupRestoreOutcome, BackupSummary };

const FILTERS = [{ name: 'Haruspex backup', extensions: ['gz', 'tgz'] }];

/** Whether this window can restore a backup: the desktop app, not a browser. */
export function canRestoreHere(): boolean {
	return hasSaveDialog();
}

/** Ask for a backup file and check it. Null when the dialog was cancelled. */
export async function pickBackupToRestore(): Promise<BackupSummary | null> {
	const path = await open({ filters: FILTERS, multiple: false, directory: false });
	if (typeof path !== 'string') return null;
	return rpc.backup_inspect({ path });
}

/**
 * Restore `backup` at a restart, which starts now. With `passphrase`, its
 * saved secrets come back too; Rust checks the passphrase first.
 */
export async function restoreAndRestart(backup: BackupSummary, passphrase = ''): Promise<void> {
	await rpc.backup_restore_stage({ path: backup.file, passphrase: passphrase || null });
}

/** "20 Dec 2026, 03:00" for an RFC 3339 time; the text itself when it isn't one. */
export function madeAt(createdAt: string): string {
	const when = new Date(createdAt);
	if (Number.isNaN(when.getTime())) return createdAt;
	return when.toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
}

/** One line on what a backup is. */
export function describeBackup(b: BackupSummary): string {
	if (b.encrypted) {
		const made = b.createdAt ? `Made ${madeAt(b.createdAt)}` : 'Made at an unknown time';
		return [made, formatBytes(b.bytes), 'encrypted'].join(' · ');
	}
	const parts = [`Made ${madeAt(b.createdAt)} by Haruspex ${b.appVersion}`, formatBytes(b.bytes)];
	if (b.withModels) parts.push('with models');
	return parts.join(' · ');
}

/** What to say about a restore that ran at this start. */
export function describeOutcome(o: BackupRestoreOutcome): { text: string; ok: boolean } {
	if (o.error) return { text: `The backup wasn't restored: ${o.error}`, ok: false };
	const made = o.createdAt ? ` from ${madeAt(o.createdAt)}` : '';
	const kept = o.previous ? ` What was here is in ${o.previous}.` : '';
	const n = o.secrets ?? 0;
	const secrets =
		n === 1 ? ' 1 saved secret came back.' : n > 1 ? ` ${n} saved secrets came back.` : '';
	return { text: `Restored the backup${made}.${secrets}${kept}`, ok: true };
}

/** Say how a restore at this start went, if one ran. */
export async function showRestoreOutcome(): Promise<void> {
	if (!canRestoreHere()) return;
	const outcome = await rpc.backup_restore_outcome();
	if (!outcome) return;
	const { text, ok } = describeOutcome(outcome);
	showToast(text, { kind: ok ? 'success' : 'error', duration: 15000 });
}
