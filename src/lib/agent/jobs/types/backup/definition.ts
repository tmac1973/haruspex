import type { JobTypeDefinition } from '#lib/agent/jobs/types/types.ts';
import Editor from '#lib/agent/jobs/types/backup/Editor.svelte';
import {
	backupConfigToJson,
	backupDefaults,
	parseBackupConfig,
	validateBackup,
	type BackupConfig
} from '#lib/agent/jobs/types/backup/config.ts';

export const backupJobType: JobTypeDefinition = {
	id: 'backup',
	label: 'Back up',
	description:
		'Saves a backup of Haruspex to a folder, an SFTP server, an S3 bucket or Google Drive, on a schedule.',
	badgeLabel: 'backup',
	hasPlannedSteps: false,
	supportsSchedule: true,
	usesModel: false,
	workingDirLabel: {
		label: 'Backup folder',
		title:
			'For backups to a folder here. Each run saves haruspex-backup-<time>.tar.gz in it and removes the oldest beyond Keep. Pick a folder outside Haruspex’s data, such as a mounted drive or a synced folder.'
	},
	usesWorkingDir: (config) => (config as unknown as BackupConfig).target === 'folder',
	Editor,
	configDefaults: () => ({ ...backupDefaults() }),
	configFromJob: (typeConfig) => ({ ...parseBackupConfig(typeConfig) }),
	configToJson: (config) => backupConfigToJson(config as unknown as BackupConfig),
	validate: (input) => validateBackup(input.config as unknown as BackupConfig, input.workingDir),
	persistSteps: () => []
};
