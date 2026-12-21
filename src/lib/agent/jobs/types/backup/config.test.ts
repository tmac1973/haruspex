import { describe, expect, it } from 'vitest';
import {
	backupConfigToJson,
	backupDefaults,
	DRIVE_FOLDER,
	driveDefaults,
	driveProblem,
	isHostKey,
	KEEP_DEFAULT,
	parseBackupConfig,
	s3Defaults,
	s3Problem,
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
			what: 'mine',
			target: 'folder',
			sftp: sftpDefaults(),
			s3: s3Defaults(),
			drive: driveDefaults(),
			keep: KEEP_DEFAULT,
			withModels: false,
			passphraseRef: '',
			encrypt: false
		});
		expect(sftpDefaults().port).toBe(22);
		expect(parseBackupConfig(null)).toEqual(backupDefaults());
	});

	it('reads back what it writes, and ignores what it does not know', () => {
		const c: BackupConfig = {
			...sftpJob({ path: 'backups', port: 2222, keyPassphraseRef: 'ab-12' }),
			what: 'server',
			keep: 3,
			withModels: true,
			passphraseRef: '1b9d6bcd-bbfd-4b2d-9b5d-ab8dfbbd4bed',
			encrypt: true
		};
		expect(parseBackupConfig(backupConfigToJson(c))).toEqual(c);
		expect(parseBackupConfig('{"passphraseRef":"../etc"}').passphraseRef).toBe('');
		expect(parseBackupConfig('{"sftp":{"keyPassphraseRef":"../etc"}}').sftp.keyPassphraseRef).toBe(
			''
		);
		expect(parseBackupConfig('{"target":"dropbox"}').target).toBe('folder');
		expect(parseBackupConfig('{"what":"server"}').what).toBe('server');
		expect(parseBackupConfig('{"what":"everyone"}').what).toBe('mine');
		expect(parseBackupConfig('{"target":"drive"}').target).toBe('drive');
		expect(parseBackupConfig('{"drive":{"tokenRef":"../etc"}}').drive.tokenRef).toBe('');
		expect(parseBackupConfig('{"s3":{"secretKeyRef":"../etc"}}').s3.secretKeyRef).toBe('');
		expect(parseBackupConfig('{"keep":"3","withModels":1,"encrypt":"yes"}')).toEqual(
			backupDefaults()
		);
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

function s3Job(over: Partial<BackupConfig['s3']> = {}): BackupConfig {
	return {
		...backupDefaults(),
		target: 's3',
		s3: {
			...s3Defaults(),
			endpoint: 'https://s3.example.com',
			bucket: 'b',
			accessKey: 'AK',
			secretKeyRef: 'sk',
			...over
		}
	};
}

describe('S3 settings', () => {
	it('reads back what it writes, trimmed', () => {
		const c = s3Job({ region: 'eu-west-1', prefix: 'haruspex' });
		expect(parseBackupConfig(backupConfigToJson(c))).toEqual(c);
		const spaced = s3Job({ endpoint: ' https://s3.example.com ', bucket: ' b ' });
		expect(parseBackupConfig(backupConfigToJson(spaced)).s3).toEqual(s3Job().s3);
	});

	it('needs an endpoint, a bucket and both keys', () => {
		expect(validateBackup(s3Job())).toBeNull();
		expect(s3Problem(s3Job({ endpoint: 's3.example.com' }).s3)).toContain('Endpoint');
		expect(s3Problem(s3Job({ endpoint: 'https://a b' }).s3)).toContain('Endpoint');
		expect(s3Problem(s3Job({ endpoint: 'http://minio.lan:9000' }).s3)).toBeNull();
		expect(validateBackup(s3Job({ bucket: '' }))).toContain('Bucket');
		expect(validateBackup(s3Job({ accessKey: ' ' }))).toContain('Access key');
		expect(validateBackup(s3Job({ secretKeyRef: '' }))).toContain('Secret key');
	});
});

function driveJob(over: Partial<BackupConfig['drive']> = {}): BackupConfig {
	return {
		...backupDefaults(),
		target: 'drive',
		drive: { ...driveDefaults(), account: 'me@example.com', tokenRef: 'tok', ...over }
	};
}

describe('Google Drive settings', () => {
	it('reads back what it writes, trimmed', () => {
		const c = driveJob({ folder: 'Backups' });
		expect(parseBackupConfig(backupConfigToJson(c))).toEqual(c);
		expect(parseBackupConfig(backupConfigToJson(driveJob({ folder: ' Backups ' }))).drive).toEqual(
			c.drive
		);
	});

	it('needs a sign-in, and a folder that is one name', () => {
		expect(DRIVE_FOLDER).toBe('Haruspex backups');
		expect(validateBackup(driveJob())).toBeNull();
		expect(validateBackup(driveJob({ tokenRef: '' }))).toContain('Sign in to Google');
		expect(driveProblem(driveJob({ folder: 'a/b' }).drive)).toContain('one name');
	});
});
