/**
 * A backup job's settings: where backups go (the job's working directory,
 * or a folder on an SFTP server), how many to keep there, whether a
 * whole-instance backup takes the models too, and which secret holds the
 * passphrase its saved secrets are sealed with. `haruspex-core`'s
 * `jobs/pipelines/backup.rs` reads the same keys.
 */

/** Where backups go. */
export type BackupTargetKind = 'folder' | 'sftp';

/** A folder on another machine, over SFTP with a key. */
export interface SftpConfig {
	host: string;
	port: number;
	user: string;
	/** The folder on the server; a relative one starts in the user's home. */
	path: string;
	/** The private key, a file on this computer. */
	keyFile: string;
	/** The server's host key fingerprint the job trusts (`SHA256:…`); Test connection sets it. */
	hostKey: string;
	/** The secret the key's passphrase is kept under, as `backup:<ref>`; empty when it has none. */
	keyPassphraseRef: string;
}

export interface BackupConfig {
	target: BackupTargetKind;
	sftp: SftpConfig;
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

export const SFTP_PORT = 22;

const REF = /^[A-Za-z0-9-]{1,64}$/;

export function sftpDefaults(): SftpConfig {
	return {
		host: '',
		port: SFTP_PORT,
		user: '',
		path: '',
		keyFile: '',
		hostKey: '',
		keyPassphraseRef: ''
	};
}

export function backupDefaults(): BackupConfig {
	return {
		target: 'folder',
		sftp: sftpDefaults(),
		keep: KEEP_DEFAULT,
		withModels: false,
		passphraseRef: ''
	};
}

function parseSftp(raw: unknown): SftpConfig {
	const out = sftpDefaults();
	if (!raw || typeof raw !== 'object') return out;
	const r = raw as Record<string, unknown>;
	for (const k of ['host', 'user', 'path', 'keyFile', 'hostKey'] as const) {
		if (typeof r[k] === 'string') out[k] = r[k];
	}
	if (typeof r.port === 'number' && Number.isInteger(r.port)) out.port = r.port;
	if (typeof r.keyPassphraseRef === 'string' && REF.test(r.keyPassphraseRef)) {
		out.keyPassphraseRef = r.keyPassphraseRef;
	}
	return out;
}

export function parseBackupConfig(typeConfig: string | null): BackupConfig {
	const out = backupDefaults();
	if (!typeConfig) return out;
	try {
		const raw = JSON.parse(typeConfig) as Partial<BackupConfig>;
		if (raw.target === 'folder' || raw.target === 'sftp') out.target = raw.target;
		out.sftp = parseSftp(raw.sftp);
		if (typeof raw.keep === 'number' && Number.isInteger(raw.keep)) out.keep = raw.keep;
		if (typeof raw.withModels === 'boolean') out.withModels = raw.withModels;
		if (typeof raw.passphraseRef === 'string' && REF.test(raw.passphraseRef)) {
			out.passphraseRef = raw.passphraseRef;
		}
	} catch {
		// Malformed: the editor shows the defaults.
	}
	return out;
}

export function backupConfigToJson(c: BackupConfig): string {
	const s = c.sftp;
	return JSON.stringify({
		target: c.target,
		// Kept for a folder job too, so switching back and forth loses nothing.
		sftp: {
			host: s.host.trim(),
			port: s.port,
			user: s.user.trim(),
			path: s.path.trim(),
			keyFile: s.keyFile.trim(),
			hostKey: s.hostKey.trim(),
			keyPassphraseRef: s.keyPassphraseRef
		},
		keep: c.keep,
		withModels: c.withModels,
		passphraseRef: c.passphraseRef
	});
}

/** What's wrong with the SFTP settings for Test connection, or null. */
export function sftpProblem(s: SftpConfig): string | null {
	if (!s.host.trim() || /\s/.test(s.host.trim())) return 'Set the Host.';
	if (!Number.isInteger(s.port) || s.port < 1 || s.port > 65535)
		return 'Set a Port from 1 to 65535.';
	if (!s.user.trim()) return 'Set the User.';
	if (!s.keyFile.trim()) return 'Pick the Key file.';
	return null;
}

/** Whether `s` looks like an OpenSSH SHA-256 fingerprint. */
export function isHostKey(s: string): boolean {
	return /^SHA256:[A-Za-z0-9+/]{43}=?$/.test(s.trim());
}

/**
 * What's wrong with the settings, or null. `workingDir` is the backup folder,
 * needed only when backups go to a folder here.
 */
export function validateBackup(c: BackupConfig, workingDir = ''): string | null {
	if (!Number.isInteger(c.keep) || c.keep < 1 || c.keep > KEEP_MAX) {
		return `Keep between 1 and ${KEEP_MAX} backups.`;
	}
	if (c.target === 'folder') {
		return workingDir.trim() ? null : 'Set the Backup folder.';
	}
	const problem = sftpProblem(c.sftp);
	if (problem) return problem;
	if (!isHostKey(c.sftp.hostKey)) {
		return 'Click Test connection, so the job knows the server’s host key.';
	}
	return null;
}
