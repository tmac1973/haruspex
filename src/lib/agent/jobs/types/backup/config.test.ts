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
		expect(backupDefaults()).toEqual({ keep: KEEP_DEFAULT, withModels: false });
		expect(parseBackupConfig(null)).toEqual(backupDefaults());
	});

	it('reads back what it writes, and ignores what it does not know', () => {
		const json = backupConfigToJson({ keep: 3, withModels: true });
		expect(parseBackupConfig(json)).toEqual({ keep: 3, withModels: true });
		expect(parseBackupConfig('{"keep":"3","withModels":1}')).toEqual(backupDefaults());
		expect(parseBackupConfig('not json')).toEqual(backupDefaults());
	});

	it('keeps between 1 and 100', () => {
		expect(validateBackup({ keep: 1, withModels: false })).toBeNull();
		expect(validateBackup({ keep: 100, withModels: false })).toBeNull();
		expect(validateBackup({ keep: 0, withModels: false })).toMatch(/between 1 and 100/);
		expect(validateBackup({ keep: 101, withModels: false })).toMatch(/between 1 and 100/);
		expect(validateBackup({ keep: 2.5, withModels: false })).toMatch(/between 1 and 100/);
	});
});
