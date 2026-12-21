import { describe, expect, it } from 'vitest';
import { backupJobType } from './definition';
import { backupDefaults } from './config';

describe('backupJobType.usesWorkingDir', () => {
	it('uses the Backup folder only for backups to a folder here', () => {
		const uses = (target: string) =>
			backupJobType.usesWorkingDir!({ ...backupDefaults(), target } as Record<string, unknown>);
		expect(uses('folder')).toBe(true);
		expect(uses('sftp')).toBe(false);
		expect(uses('s3')).toBe(false);
		expect(uses('drive')).toBe(false);
	});
});
