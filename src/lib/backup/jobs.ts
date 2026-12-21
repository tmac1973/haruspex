/**
 * The Back up jobs Settings → General → Backups lists: each one's folder is
 * where Back up now sends a backup and where its backups are listed to
 * restore from.
 */
import { parseBackupConfig } from '#lib/agent/jobs/types/backup/config.ts';
import type { BackupSummary } from '#lib/ipc/gen/BackupSummary.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import type { JobSummary } from '#lib/stores/jobs.svelte.ts';
import type { JobRunSummary } from '#lib/stores/jobRuns.svelte.ts';

/** The Back up jobs to list: not archived, oldest first as the store has them. */
export function backupJobs(jobs: JobSummary[]): JobSummary[] {
	return jobs.filter((j) => j.job_type === 'backup' && j.archived_at === null);
}

/** Where a Back up job's backups go: its folder here, or a folder on an SFTP server. */
export type BackupPlace = { kind: 'folder'; folder: string } | { kind: 'sftp'; label: string };

/** Where the job with this config and working folder backs up to. */
export function backupPlace(typeConfig: string | null, workingDir: string): BackupPlace {
	const c = parseBackupConfig(typeConfig);
	if (c.target !== 'sftp') return { kind: 'folder', folder: workingDir };
	const { user, host, port, path } = c.sftp;
	const at = port === 22 ? host : `${host}:${port}`;
	return { kind: 'sftp', label: `${user}@${at}:${path.trim() || '~'}` };
}

/** The backups in a Back up job's folder, newest first. */
export function listBackups(folder: string): Promise<BackupSummary[]> {
	return rpc.backup_list({ path: folder });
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
