import { describe, expect, it } from 'vitest';
import {
	backupConfigToJson,
	backupDefaults,
	isHostKey,
	KEEP_DEFAULT,
	parseBackupConfig,
	sftpDefaults,
	validateBackup,
	type BackupConfig
} from './config';

const HOST_KEY = 'SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s';

function sftpJob(over: Partial<BackupConfig['sftp']> = {}): BackupConfig {
	return {
		...backupDefaults(),
		target: 'sftp',
		sftp: {
			...sftpDefaults(),
			host: 'nas.local',
			user: 'tim',
			keyFile: '/home/tim/.ssh/id_ed25519',
			hostKey: HOST_KEY,
			...over
		}
	};
}

describe('backup config', () => {
	it('starts with a week of backups to a folder, and no models', () => {
		expect(backupDefaults()).toEqual({
			target: 'folder',
			sftp: sftpDefaults(),
			keep: KEEP_DEFAULT,
			withModels: false,
			passphraseRef: ''
		});
		expect(sftpDefaults().port).toBe(22);
		expect(parseBackupConfig(null)).toEqual(backupDefaults());
	});

	it('reads back what it writes, and ignores what it does not know', () => {
		const c: BackupConfig = {
			...sftpJob({ path: 'backups', port: 2222, keyPassphraseRef: 'ab-12' }),
			keep: 3,
			withModels: true,
			passphraseRef: '1b9d6bcd-bbfd-4b2d-9b5d-ab8dfbbd4bed'
		};
		expect(parseBackupConfig(backupConfigToJson(c))).toEqual(c);
		expect(parseBackupConfig('{"passphraseRef":"../etc"}').passphraseRef).toBe('');
		expect(parseBackupConfig('{"sftp":{"keyPassphraseRef":"../etc"}}').sftp.keyPassphraseRef).toBe(
			''
		);
		expect(parseBackupConfig('{"target":"s3"}').target).toBe('folder');
		expect(parseBackupConfig('{"keep":"3","withModels":1}')).toEqual(backupDefaults());
		expect(parseBackupConfig('not json')).toEqual(backupDefaults());
	});

	it('writes the SFTP settings trimmed', () => {
		const json = JSON.parse(backupConfigToJson(sftpJob({ host: ' nas.local ', path: ' b/ ' })));
		expect(json.sftp.host).toBe('nas.local');
		expect(json.sftp.path).toBe('b/');
	});

	it('keeps between 1 and 100', () => {
		const ok = (c: BackupConfig) => validateBackup(c, '/b');
		expect(ok({ ...backupDefaults(), keep: 1 })).toBeNull();
		expect(ok({ ...backupDefaults(), keep: 100 })).toBeNull();
		expect(ok({ ...backupDefaults(), keep: 0 })).toMatch(/between 1 and 100/);
		expect(ok({ ...backupDefaults(), keep: 101 })).toMatch(/between 1 and 100/);
		expect(ok({ ...backupDefaults(), keep: 2.5 })).toMatch(/between 1 and 100/);
	});

	it('needs a folder for a folder job, and not for an SFTP one', () => {
		expect(validateBackup(backupDefaults(), ' ')).toMatch(/Backup folder/);
		expect(validateBackup(sftpJob(), '')).toBeNull();
	});

	it('needs a host, user, key and trusted host key for an SFTP job', () => {
		expect(validateBackup(sftpJob({ host: '' }))).toMatch(/Host/);
		expect(validateBackup(sftpJob({ host: 'a b' }))).toMatch(/Host/);
		expect(validateBackup(sftpJob({ port: 0 }))).toMatch(/Port/);
		expect(validateBackup(sftpJob({ user: ' ' }))).toMatch(/User/);
		expect(validateBackup(sftpJob({ keyFile: '' }))).toMatch(/Key file/);
		expect(validateBackup(sftpJob({ hostKey: '' }))).toMatch(/Test connection/);
		expect(validateBackup(sftpJob({ hostKey: 'SHA256:short' }))).toMatch(/Test connection/);
	});

	it('knows a host key fingerprint', () => {
		expect(isHostKey(HOST_KEY)).toBe(true);
		expect(isHostKey(` ${HOST_KEY} `)).toBe(true);
		expect(isHostKey('MD5:aa:bb')).toBe(false);
		expect(isHostKey('SHA256:abc')).toBe(false);
	});
});
