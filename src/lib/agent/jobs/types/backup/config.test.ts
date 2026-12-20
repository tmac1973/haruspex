import { describe, expect, it } from 'vitest';
import {
	backupConfigToJson,
	backupDefaults,
	KEEP_DEFAULT,
	parseBackupConfig,
	validateBackup
} from './config';

describe('backup config', () => {
	it('starts with a week of backups and no models', () => {
		expect(backupDefaults()).toEqual({ keep: KEEP_DEFAULT, withModels: false, passphraseRef: '' });
		expect(parseBackupConfig(null)).toEqual(backupDefaults());
	});

	it('reads back what it writes, and ignores what it does not know', () => {
		const c = { keep: 3, withModels: true, passphraseRef: '1b9d6bcd-bbfd-4b2d-9b5d-ab8dfbbd4bed' };
		expect(parseBackupConfig(backupConfigToJson(c))).toEqual(c);
		expect(parseBackupConfig('{"passphraseRef":"../etc"}').passphraseRef).toBe('');
		expect(parseBackupConfig('{"keep":"3","withModels":1}')).toEqual(backupDefaults());
		expect(parseBackupConfig('not json')).toEqual(backupDefaults());
	});

	it('keeps between 1 and 100', () => {
		expect(validateBackup({ ...backupDefaults(), keep: 1 })).toBeNull();
		expect(validateBackup({ ...backupDefaults(), keep: 100 })).toBeNull();
		expect(validateBackup({ ...backupDefaults(), keep: 0 })).toMatch(/between 1 and 100/);
		expect(validateBackup({ ...backupDefaults(), keep: 101 })).toMatch(/between 1 and 100/);
		expect(validateBackup({ ...backupDefaults(), keep: 2.5 })).toMatch(/between 1 and 100/);
	});
});
