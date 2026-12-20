/**
 * A backup job's settings: how many backups to keep in its folder, whether
 * a whole-instance backup takes the models too, and which secret holds the
 * passphrase its saved secrets are sealed with. The folder is the
 * job's working directory. `haruspex-core`'s `jobs/pipelines/backup.rs`
 * reads the same keys.
 */

export interface BackupConfig {
	/** Backups kept in the folder, the new one included. */
	keep: number;
	/** Put the downloaded models in too. Ignored for a server user's own backup. */
	withModels: boolean;
	/**
	 * The secret the job's passphrase is kept under, as `backup:<ref>`; empty
	 * when it has none. The passphrase itself never goes in the settings.
	 */
	passphraseRef: string;
}

/** The secret-store key for a job's passphrase reference. */
export function passphraseKey(ref: string): string {
	return `backup:${ref}`;
}

export const KEEP_DEFAULT = 7;
export const KEEP_MAX = 100;

export function backupDefaults(): BackupConfig {
	return { keep: KEEP_DEFAULT, withModels: false, passphraseRef: '' };
}

export function parseBackupConfig(typeConfig: string | null): BackupConfig {
	const out = backupDefaults();
	if (!typeConfig) return out;
	try {
		const raw = JSON.parse(typeConfig) as Partial<BackupConfig>;
		if (typeof raw.keep === 'number' && Number.isInteger(raw.keep)) out.keep = raw.keep;
		if (typeof raw.withModels === 'boolean') out.withModels = raw.withModels;
		if (typeof raw.passphraseRef === 'string' && /^[A-Za-z0-9-]{1,64}$/.test(raw.passphraseRef)) {
			out.passphraseRef = raw.passphraseRef;
		}
	} catch {
		// Malformed: the editor shows the defaults.
	}
	return out;
}

export function backupConfigToJson(c: BackupConfig): string {
	return JSON.stringify({ keep: c.keep, withModels: c.withModels, passphraseRef: c.passphraseRef });
}

/** What's wrong with the settings, or null. */
export function validateBackup(c: BackupConfig): string | null {
	if (!Number.isInteger(c.keep) || c.keep < 1 || c.keep > KEEP_MAX) {
		return `Keep between 1 and ${KEEP_MAX} backups.`;
	}
	return null;
}
