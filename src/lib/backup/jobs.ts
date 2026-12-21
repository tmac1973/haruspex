/**
 * The Back up jobs Settings → General → Backups lists: where each one saves
 * (a folder here, one on an SFTP server, an S3 bucket or a Google Drive folder) is where Back up now sends a
 * backup and where its backups are listed to restore from.
 */
import {
	DRIVE_FOLDER,
	parseBackupConfig,
	type DriveConfig,
	type S3Config,
	type SftpConfig
} from '#lib/agent/jobs/types/backup/config.ts';
import type { BackupDriveArgs } from '#lib/ipc/gen/BackupDriveArgs.ts';
import type { BackupS3Args } from '#lib/ipc/gen/BackupS3Args.ts';
import type { BackupSftpListArgs } from '#lib/ipc/gen/BackupSftpListArgs.ts';
import type { BackupSummary } from '#lib/ipc/gen/BackupSummary.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import type { JobSummary } from '#lib/stores/jobs.svelte.ts';
import type { JobRunSummary } from '#lib/stores/jobRuns.svelte.ts';

/** The Back up jobs to list: not archived, oldest first as the store has them. */
export function backupJobs(jobs: JobSummary[]): JobSummary[] {
	return jobs.filter((j) => j.job_type === 'backup' && j.archived_at === null);
}

/** Where a Back up job's backups go: its folder here, a folder on an SFTP server, a bucket, or Drive. */
export type BackupPlace =
	| { kind: 'folder'; folder: string }
	| { kind: 'sftp'; label: string; sftp: SftpConfig }
	| { kind: 's3'; label: string; s3: S3Config }
	| { kind: 'drive'; label: string; drive: DriveConfig };

/** A place on another machine, which a restore downloads from first. */
export type RemotePlace = Exclude<BackupPlace, { kind: 'folder' }>;

/** Where the job with this config and working folder backs up to. */
export function backupPlace(typeConfig: string | null, workingDir: string): BackupPlace {
	const c = parseBackupConfig(typeConfig);
	if (c.target === 'drive') {
		const folder = c.drive.folder.trim() || DRIVE_FOLDER;
		return { kind: 'drive', label: `Google Drive: ${folder}`, drive: c.drive };
	}
	if (c.target === 's3') {
		const prefix = c.s3.prefix.trim().replace(/^\/+|\/+$/g, '');
		return { kind: 's3', label: [c.s3.bucket.trim(), prefix].filter(Boolean).join('/'), s3: c.s3 };
	}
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

/** What the S3 commands need of a job's settings. */
export function s3Args(b: S3Config): BackupS3Args {
	return {
		endpoint: b.endpoint.trim(),
		region: b.region.trim() || null,
		bucket: b.bucket.trim(),
		prefix: b.prefix.trim(),
		accessKey: b.accessKey.trim(),
		secretKeyRef: b.secretKeyRef || null
	};
}

/** What the Drive commands need of a job's settings. */
export function driveArgs(d: DriveConfig): BackupDriveArgs {
	return {
		folder: d.folder.trim() || null,
		account: d.account || null,
		tokenRef: d.tokenRef || null
	};
}

/** The backups where a Back up job saves them, newest first. */
export function listBackups(place: BackupPlace): Promise<BackupSummary[]> {
	if (place.kind === 'sftp') return rpc.backup_sftp_list(sftpArgs(place.sftp));
	if (place.kind === 's3') return rpc.backup_s3_list(s3Args(place.s3));
	if (place.kind === 'drive') return rpc.backup_drive_list(driveArgs(place.drive));
	return rpc.backup_list({ path: place.folder });
}

/** The file name of a backup, whichever machine its path is on. */
export function backupName(file: string): string {
	return file.split(/[\\/]/).pop() ?? file;
}

/**
 * Restore a backup on a job's SFTP server, in its bucket or in its Drive folder at a restart,
 * which starts now. Rust downloads it into Haruspex's data folder first,
 * then checks it and the passphrase as for a file here.
 */
export function restoreFromRemote(
	place: RemotePlace,
	backup: BackupSummary,
	passphrase = ''
): Promise<void> {
	const rest = { name: backupName(backup.file), passphrase: passphrase || null };
	if (place.kind === 's3') return rpc.backup_s3_restore_stage({ ...s3Args(place.s3), ...rest });
	if (place.kind === 'drive') {
		return rpc.backup_drive_restore_stage({ ...driveArgs(place.drive), ...rest });
	}
	return rpc.backup_sftp_restore_stage({ ...sftpArgs(place.sftp), ...rest });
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
