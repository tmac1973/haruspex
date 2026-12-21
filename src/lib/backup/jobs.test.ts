import { describe, expect, it } from 'vitest';
import {
	backupJobs,
	backupName,
	backupPlace,
	describeRunEnd,
	driveArgs,
	s3Args,
	sftpArgs
} from './jobs';
import { driveDefaults, s3Defaults, sftpDefaults } from '#lib/agent/jobs/types/backup/config.ts';
import type { JobSummary } from '#lib/stores/jobs.svelte.ts';

function job(id: number, job_type: string, archived_at: number | null = null): JobSummary {
	return {
		id,
		name: `Job ${id}`,
		description: null,
		working_dir: `/b/${id}`,
		auto_approve_tools: false,
		job_type,
		schedule_kind: 'manual',
		schedule_config: null,
		next_due_at: null,
		parent_job_id: null,
		parent_run_id: null,
		created_at: 0,
		updated_at: 0,
		step_count: 0,
		archived_at
	} as JobSummary;
}

describe('backupJobs', () => {
	it('keeps the Back up jobs that are not archived', () => {
		const jobs = [job(1, 'backup'), job(2, 'research'), job(3, 'backup', 5), job(4, 'backup')];
		expect(backupJobs(jobs).map((j) => j.id)).toEqual([1, 4]);
	});
});

describe('describeRunEnd', () => {
	it('says nothing while the run is going', () => {
		expect(describeRunEnd({ status: 'running', error: null }, 'Nightly')).toBeNull();
		expect(describeRunEnd({ status: 'queued', error: null }, 'Nightly')).toBeNull();
	});

	it('says how it ended', () => {
		expect(describeRunEnd({ status: 'succeeded', error: null }, 'Nightly')).toEqual({
			text: 'Nightly: backed up.',
			ok: true
		});
		expect(describeRunEnd({ status: 'failed', error: 'Disk full' }, 'Nightly')).toEqual({
			text: 'Nightly: the backup failed: Disk full',
			ok: false
		});
		expect(describeRunEnd({ status: 'interrupted', error: null }, 'Nightly')).toEqual({
			text: 'Nightly: the backup failed.',
			ok: false
		});
		expect(describeRunEnd({ status: 'cancelled', error: null }, 'Nightly')?.ok).toBe(false);
	});
});

describe('backupPlace', () => {
	it('is the working folder for a folder job', () => {
		expect(backupPlace(null, '/b')).toEqual({ kind: 'folder', folder: '/b' });
		expect(backupPlace('{"target":"folder"}', '/b')).toEqual({ kind: 'folder', folder: '/b' });
	});

	it('names the server for an SFTP job', () => {
		const sftp = (s: object) => backupPlace(JSON.stringify({ target: 'sftp', sftp: s }), '');
		expect(sftp({ host: 'nas', user: 'tim', path: 'backups' })).toMatchObject({
			kind: 'sftp',
			label: 'tim@nas:backups'
		});
		expect(sftp({ host: 'nas', port: 2222, user: 'tim', path: '' })).toMatchObject({
			kind: 'sftp',
			label: 'tim@nas:2222:~',
			sftp: { host: 'nas', port: 2222 }
		});
	});
});

describe('sftpArgs', () => {
	it('passes the settings trimmed, and no key passphrase as null', () => {
		const s = {
			...sftpDefaults(),
			host: ' nas ',
			user: 'tim ',
			path: ' b ',
			keyFile: ' /k ',
			hostKey: ' SHA256:x '
		};
		expect(sftpArgs(s)).toEqual({
			host: 'nas',
			port: 22,
			user: 'tim',
			path: 'b',
			keyFile: '/k',
			keyPassphraseRef: null,
			hostKey: 'SHA256:x'
		});
		expect(sftpArgs({ ...s, keyPassphraseRef: 'ab' }).keyPassphraseRef).toBe('ab');
	});
});

describe('backupName', () => {
	it('is the last part of a path on any machine', () => {
		expect(backupName('backups/haruspex-backup-1.tar.gz')).toBe('haruspex-backup-1.tar.gz');
		expect(backupName('C:\\b\\haruspex-backup-1.tar.gz')).toBe('haruspex-backup-1.tar.gz');
		expect(backupName('haruspex-backup-1.tar.gz')).toBe('haruspex-backup-1.tar.gz');
	});
});

describe('S3 places', () => {
	const s3 = (over: object) =>
		backupPlace(JSON.stringify({ target: 's3', s3: { ...s3Defaults(), ...over } }), '/b');

	it('names the bucket and its folder', () => {
		expect(s3({ bucket: 'b', prefix: '/haruspex/' })).toMatchObject({
			kind: 's3',
			label: 'b/haruspex'
		});
		expect(s3({ bucket: 'b' })).toMatchObject({ kind: 's3', label: 'b' });
	});

	it('passes the settings trimmed, and no region or secret as null', () => {
		const b = {
			...s3Defaults(),
			endpoint: ' https://s3.example.com ',
			bucket: ' b ',
			prefix: ' haruspex ',
			accessKey: ' AK '
		};
		expect(s3Args(b)).toEqual({
			endpoint: 'https://s3.example.com',
			region: null,
			bucket: 'b',
			prefix: 'haruspex',
			accessKey: 'AK',
			secretKeyRef: null
		});
		expect(s3Args({ ...b, region: 'eu-west-1', secretKeyRef: 'sk' })).toMatchObject({
			region: 'eu-west-1',
			secretKeyRef: 'sk'
		});
	});
});

describe('Google Drive places', () => {
	const drive = (over: object) =>
		backupPlace(JSON.stringify({ target: 'drive', drive: { ...driveDefaults(), ...over } }), '/b');

	it('names the folder, or the default one', () => {
		expect(drive({ folder: 'Mine' })).toMatchObject({ kind: 'drive', label: 'Google Drive: Mine' });
		expect(drive({})).toMatchObject({ label: 'Google Drive: Haruspex backups' });
	});

	it('passes empty settings as null', () => {
		expect(driveArgs(driveDefaults())).toEqual({ folder: null, account: null, tokenRef: null });
		expect(driveArgs({ folder: ' Mine ', account: 'me@example.com', tokenRef: 'tok' })).toEqual({
			folder: 'Mine',
			account: 'me@example.com',
			tokenRef: 'tok'
		});
	});
});
