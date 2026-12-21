/**
 * A backup job's settings: where backups go (the job's working directory,
 * a folder on an SFTP server, an S3 bucket or a Google Drive folder), how many to keep there, whether a
 * whole-instance backup takes the models too, and which secret holds the
 * passphrase its saved secrets are sealed with. `haruspex-core`'s
 * `jobs/pipelines/backup.rs` reads the same keys.
 */

/** Where backups go. */
export type BackupTargetKind = 'folder' | 'sftp' | 's3' | 'drive';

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

/** A bucket in S3-compatible object storage, with an access key. */
export interface S3Config {
	/** The service's address, `https://…`. */
	endpoint: string;
	/** The region requests are signed for; empty is `us-east-1`. */
	region: string;
	bucket: string;
	/** What each backup's key starts with, such as `haruspex/`; may be empty. */
	prefix: string;
	accessKey: string;
	/** The secret the secret key is kept under, as `backup:<ref>`. */
	secretKeyRef: string;
}

/** A folder in the user's Google Drive, signed in with their own Google client. */
export interface DriveConfig {
	/** The folder's name at the top of My Drive; empty is {@link DRIVE_FOLDER}. Haruspex makes it. */
	folder: string;
	/** The signed-in account, shown in the editor; empty before the sign-in. */
	account: string;
	/** The secret the sign-in is kept under, as `backup:<ref>`. */
	tokenRef: string;
}

/** The Drive folder backups go in when the job names none (`DRIVE_FOLDER` in Rust). */
export const DRIVE_FOLDER = 'Haruspex backups';

/**
 * What a server user's job backs up: their own data, or (an admin's only)
 * the whole server. The desktop and a server with no users always back up
 * everything.
 */
export type BackupWhat = 'mine' | 'server';

export interface BackupConfig {
	what: BackupWhat;
	target: BackupTargetKind;
	sftp: SftpConfig;
	s3: S3Config;
	drive: DriveConfig;
	/** Backups kept in the folder, the new one included. */
	keep: number;
	/** Put the downloaded models in too. Ignored for a server user's own backup. */
	withModels: boolean;
	/**
	 * The secret the job's passphrase is kept under, as `backup:<ref>`; empty
	 * when it has none. The passphrase itself never goes in the settings.
	 */
	passphraseRef: string;
	/**
	 * Encrypt the whole archive with the passphrase before it leaves the
	 * machine (`.tar.gz.enc`). Only with a passphrase: the job fails without one.
	 */
	encrypt: boolean;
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

export function s3Defaults(): S3Config {
	return { endpoint: '', region: '', bucket: '', prefix: '', accessKey: '', secretKeyRef: '' };
}

export function driveDefaults(): DriveConfig {
	return { folder: '', account: '', tokenRef: '' };
}

export function backupDefaults(): BackupConfig {
	return {
		what: 'mine',
		target: 'folder',
		sftp: sftpDefaults(),
		s3: s3Defaults(),
		drive: driveDefaults(),
		keep: KEEP_DEFAULT,
		withModels: false,
		passphraseRef: '',
		encrypt: false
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

function parseS3(raw: unknown): S3Config {
	const out = s3Defaults();
	if (!raw || typeof raw !== 'object') return out;
	const r = raw as Record<string, unknown>;
	for (const k of ['endpoint', 'region', 'bucket', 'prefix', 'accessKey'] as const) {
		if (typeof r[k] === 'string') out[k] = r[k];
	}
	if (typeof r.secretKeyRef === 'string' && REF.test(r.secretKeyRef)) {
		out.secretKeyRef = r.secretKeyRef;
	}
	return out;
}

function parseDrive(raw: unknown): DriveConfig {
	const out = driveDefaults();
	if (!raw || typeof raw !== 'object') return out;
	const r = raw as Record<string, unknown>;
	if (typeof r.folder === 'string') out.folder = r.folder;
	if (typeof r.account === 'string') out.account = r.account;
	if (typeof r.tokenRef === 'string' && REF.test(r.tokenRef)) out.tokenRef = r.tokenRef;
	return out;
}

const TARGETS: readonly BackupTargetKind[] = ['folder', 'sftp', 's3', 'drive'];

export function parseBackupConfig(typeConfig: string | null): BackupConfig {
	const out = backupDefaults();
	if (!typeConfig) return out;
	try {
		const raw = JSON.parse(typeConfig) as Partial<BackupConfig>;
		if (raw.what === 'mine' || raw.what === 'server') out.what = raw.what;
		if (TARGETS.includes(raw.target as BackupTargetKind)) out.target = raw.target!;
		out.sftp = parseSftp(raw.sftp);
		out.s3 = parseS3(raw.s3);
		out.drive = parseDrive(raw.drive);
		if (typeof raw.keep === 'number' && Number.isInteger(raw.keep)) out.keep = raw.keep;
		if (typeof raw.withModels === 'boolean') out.withModels = raw.withModels;
		if (typeof raw.passphraseRef === 'string' && REF.test(raw.passphraseRef)) {
			out.passphraseRef = raw.passphraseRef;
		}
		if (typeof raw.encrypt === 'boolean') out.encrypt = raw.encrypt;
	} catch {
		// Malformed: the editor shows the defaults.
	}
	return out;
}

export function backupConfigToJson(c: BackupConfig): string {
	const s = c.sftp;
	const b = c.s3;
	return JSON.stringify({
		what: c.what,
		target: c.target,
		// Both kept whatever the target, so switching back and forth loses nothing.
		sftp: {
			host: s.host.trim(),
			port: s.port,
			user: s.user.trim(),
			path: s.path.trim(),
			keyFile: s.keyFile.trim(),
			hostKey: s.hostKey.trim(),
			keyPassphraseRef: s.keyPassphraseRef
		},
		s3: {
			endpoint: b.endpoint.trim(),
			region: b.region.trim(),
			bucket: b.bucket.trim(),
			prefix: b.prefix.trim(),
			accessKey: b.accessKey.trim(),
			secretKeyRef: b.secretKeyRef
		},
		drive: {
			folder: c.drive.folder.trim(),
			account: c.drive.account,
			tokenRef: c.drive.tokenRef
		},
		keep: c.keep,
		withModels: c.withModels,
		passphraseRef: c.passphraseRef,
		encrypt: c.encrypt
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

/** What's wrong with the S3 settings for Test connection, or null. */
export function s3Problem(b: S3Config): string | null {
	const endpoint = b.endpoint.trim();
	if (!/^https?:\/\/\S+$/.test(endpoint)) return 'Set the Endpoint, starting https://.';
	if (!b.bucket.trim()) return 'Set the Bucket.';
	if (!b.accessKey.trim()) return 'Set the Access key.';
	if (!b.secretKeyRef) return 'Type the Secret key.';
	return null;
}

/** What's wrong with the Drive settings for Test connection, or null. */
export function driveProblem(d: DriveConfig): string | null {
	if (/[/\\]/.test(d.folder)) return 'A Drive folder is one name, with no / in it.';
	if (!d.tokenRef) return 'Sign in to Google.';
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
	if (c.target === 's3') return s3Problem(c.s3);
	if (c.target === 'drive') return driveProblem(c.drive);
	const problem = sftpProblem(c.sftp);
	if (problem) return problem;
	if (!isHostKey(c.sftp.hostKey)) {
		return 'Click Test connection, so the job knows the server’s host key.';
	}
	return null;
}
