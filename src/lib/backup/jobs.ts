/**
 * The Back up jobs Settings → General → Backups lists: where each one saves
 * (a folder here, or one on an SFTP server) is where Back up now sends a
 * backup and where its backups are listed to restore from.
 */
import { parseBackupConfig, type SftpConfig } from '#lib/agent/jobs/types/backup/config.ts';
import type { BackupSftpListArgs } from '#lib/ipc/gen/BackupSftpListArgs.ts';
import type { BackupSummary } from '#lib/ipc/gen/BackupSummary.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import type { JobSummary } from '#lib/stores/jobs.svelte.ts';
import type { JobRunSummary } from '#lib/stores/jobRuns.svelte.ts';

/** The Back up jobs to list: not archived, oldest first as the store has them. */
export function backupJobs(jobs: JobSummary[]): JobSummary[] {
	return jobs.filter((j) => j.job_type === 'backup' && j.archived_at === null);
}

/** Where a Back up job's backups go: its folder here, or a folder on an SFTP server. */
export type BackupPlace =
	{ kind: 'folder'; folder: string } | { kind: 'sftp'; label: string; sftp: SftpConfig };

/** Where the job with this config and working folder backs up to. */
export function backupPlace(typeConfig: string | null, workingDir: string): BackupPlace {
	const c = parseBackupConfig(typeConfig);
	if (c.target !== 'sftp') return { kind: 'folder', folder: workingDir };
	const { user, host, port, path } = c.sftp;
	const at = port === 22 ? host : `${host}:${port}`;
	return { kind: 'sftp', label: `${user}@${at}:${path.trim() || '~'}`, sftp: c.sftp };
}

/** What the SFTP commands need of a job's settings. */
export function sftpArgs(s: SftpConfig): BackupSftpListArgs {
	return {
		host: s.host.trim(),
		port: s.port,
		user: s.user.trim(),
		path: s.path.trim(),
		keyFile: s.keyFile.trim(),
		keyPassphraseRef: s.keyPassphraseRef || null,
		hostKey: s.hostKey.trim()
	};
}

/** The backups where a Back up job saves them, newest first. */
export function listBackups(place: BackupPlace): Promise<BackupSummary[]> {
	if (place.kind === 'sftp') return rpc.backup_sftp_list(sftpArgs(place.sftp));
	return rpc.backup_list({ path: place.folder });
}

/** The file name of a backup, whichever machine its path is on. */
export function backupName(file: string): string {
	return file.split(/[\\/]/).pop() ?? file;
}

/**
 * Restore a backup on a job's SFTP server at a restart, which starts now.
 * Rust downloads it into Haruspex's data folder first, then checks it and
 * the passphrase as for a file here.
 */
export function restoreFromServer(
	sftp: SftpConfig,
	backup: BackupSummary,
	passphrase = ''
): Promise<void> {
	return rpc.backup_sftp_restore_stage({
		...sftpArgs(sftp),
		name: backupName(backup.file),
		passphrase: passphrase || null
	});
}

/** What to say when a Back up now run has ended; null while it hasn't. */
export function describeRunEnd(
	run: Pick<JobRunSummary, 'status' | 'error'>,
	jobName: string
): { text: string; ok: boolean } | null {
	switch (run.status) {
		case 'succeeded':
			return { text: `${jobName}: backed up.`, ok: true };
		case 'cancelled':
			return { text: `${jobName}: the backup was cancelled.`, ok: false };
		case 'failed':
		case 'interrupted':
			return {
				text: `${jobName}: the backup failed${run.error ? `: ${run.error}` : '.'}`,
				ok: false
			};
		default:
			return null;
	}
}
