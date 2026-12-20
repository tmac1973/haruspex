/**
 * A backup job's settings: how many backups to keep in its folder, and
 * whether a whole-instance backup takes the models too. The folder is the
 * job's working directory. `haruspex-core`'s `jobs/pipelines/backup.rs`
 * reads the same keys.
 */

export interface BackupConfig {
	/** Backups kept in the folder, the new one included. */
	keep: number;
	/** Put the downloaded models in too. Ignored for a server user's own backup. */
	withModels: boolean;
}

export const KEEP_DEFAULT = 7;
export const KEEP_MAX = 100;

export function backupDefaults(): BackupConfig {
	return { keep: KEEP_DEFAULT, withModels: false };
}

export function parseBackupConfig(typeConfig: string | null): BackupConfig {
	const out = backupDefaults();
	if (!typeConfig) return out;
	try {
		const raw = JSON.parse(typeConfig) as Partial<BackupConfig>;
		if (typeof raw.keep === 'number' && Number.isInteger(raw.keep)) out.keep = raw.keep;
		if (typeof raw.withModels === 'boolean') out.withModels = raw.withModels;
	} catch {
		// Malformed: the editor shows the defaults.
	}
	return out;
}

export function backupConfigToJson(c: BackupConfig): string {
	return JSON.stringify({ keep: c.keep, withModels: c.withModels });
}

/** What's wrong with the settings, or null. */
export function validateBackup(c: BackupConfig): string | null {
	if (!Number.isInteger(c.keep) || c.keep < 1 || c.keep > KEEP_MAX) {
		return `Keep between 1 and ${KEEP_MAX} backups.`;
	}
	return null;
}
