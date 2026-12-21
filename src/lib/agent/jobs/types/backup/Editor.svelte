<script lang="ts">
	// The backup job's section of the job editor (see JobTypeEditorProps).
	// A folder target is the shared section's working directory; an SFTP
	// server's, an S3 bucket's or a Google Drive folder's settings are here.
	import { homeDir, join } from '@tauri-apps/api/path';
	import { open } from '@tauri-apps/plugin-dialog';
	import Tooltip from '#lib/components/Tooltip.svelte';
	import {
		DRIVE_FOLDER,
		driveProblem,
		isHostKey,
		KEEP_MAX,
		passphraseKey,
		s3Problem,
		sftpProblem,
		type BackupConfig
	} from '#lib/agent/jobs/types/backup/config.ts';
	import { driveArgs, s3Args } from '#lib/backup/jobs.ts';
	import { rpc } from '#lib/ipc/rpc.ts';
	import { hasOwnApp, readGoogleClientFile, signsInAtGoogle } from '#lib/stores/mcpOwnApp.ts';
	import { signInKey } from '#lib/stores/mcpSuites.ts';
	import { getSessionRole, isAdminSession } from '#lib/stores/sessionRole.svelte.ts';
	import { getSettings } from '#lib/stores/settings.ts';
	import { deleteSecret, setSecret } from '#lib/stores/secrets.ts';
	import { showToast } from '#lib/stores/toasts.svelte.ts';
	import { hasSaveDialog } from '#lib/utils/download.ts';
	import { errMessage } from '#lib/utils/error.ts';

	let { config = $bindable() }: { config: Record<string, unknown> } = $props();

	const cfg = config as unknown as BackupConfig;
	/** Picking a key file and Test connection need the desktop app. */
	const desktop = hasSaveDialog();
	let passphrase = $state('');
	let keyPassphrase = $state('');
	let secretKey = $state('');
	let saving = $state(false);
	let testing = $state(false);
	let tested = $state<string | null>(null);
	let signingIn = $state(false);
	/** The sign-in reference a waiting sign-in goes under, for Cancel. */
	let signingRef = '';
	/** Set by Cancel, so the sign-in's "cancelled" error shows no toast. */
	let cancelledSignIn = false;

	/** An admin on a server with users may back up the whole server, not only their own data. */
	const serverAdmin = (() => {
		const role = getSessionRole();
		return isAdminSession() && role.status === 'owner' && role.userId !== null;
	})();

	/** The Google Workspace card's own client, which the Drive sign-in can use. */
	const workspaceApp: string | null = (() => {
		const card = getSettings().integrations.mcp.servers.find(
			(s) => signsInAtGoogle(s) && hasOwnApp(s)
		);
		return card ? signInKey(card) : null;
	})();

	type RefField = 'passphraseRef' | 'keyPassphraseRef' | 'secretKeyRef';

	function getRef(field: RefField): string {
		if (field === 'passphraseRef') return cfg.passphraseRef;
		if (field === 'secretKeyRef') return cfg.s3.secretKeyRef;
		return cfg.sftp.keyPassphraseRef;
	}

	function setRef(field: RefField, ref: string) {
		if (field === 'passphraseRef') cfg.passphraseRef = ref;
		else if (field === 'secretKeyRef') cfg.s3.secretKeyRef = ref;
		else cfg.sftp.keyPassphraseRef = ref;
	}

	// A passphrase goes to the secret store as soon as it is entered; the job
	// keeps only the name it is under.
	async function saveSecret(field: RefField, value: string, what: string): Promise<boolean> {
		if (!value) return false;
		saving = true;
		try {
			const ref = getRef(field) || crypto.randomUUID();
			await setSecret(passphraseKey(ref), value);
			setRef(field, ref);
			return true;
		} catch (e) {
			showToast(`The ${what} wasn't saved: ${errMessage(e)}`, { kind: 'error' });
			return false;
		} finally {
			saving = false;
		}
	}

	async function removeSecret(field: RefField) {
		const ref = getRef(field);
		setRef(field, '');
		if (ref) await deleteSecret(passphraseKey(ref));
	}

	async function savePassphrase() {
		if (await saveSecret('passphraseRef', passphrase, 'passphrase')) passphrase = '';
	}

	async function saveKeyPassphrase() {
		if (await saveSecret('keyPassphraseRef', keyPassphrase, 'key passphrase')) keyPassphrase = '';
	}

	async function saveSecretKey() {
		if (await saveSecret('secretKeyRef', secretKey.trim(), 'secret key')) secretKey = '';
	}

	/**
	 * Where Choose… opens: the set key's folder, else ~/.ssh, which a file
	 * dialog hides as a dot folder.
	 */
	async function keyFolder(): Promise<string | undefined> {
		const set = cfg.sftp.keyFile.trim();
		if (set) {
			const cut = Math.max(set.lastIndexOf('/'), set.lastIndexOf('\\'));
			return cut > 0 ? set.slice(0, cut) : undefined;
		}
		try {
			return await join(await homeDir(), '.ssh');
		} catch {
			return undefined;
		}
	}

	async function chooseKey() {
		const picked = await open({
			multiple: false,
			directory: false,
			defaultPath: await keyFolder()
		});
		if (typeof picked === 'string') cfg.sftp.keyFile = picked;
	}

	async function testBucket() {
		const problem = s3Problem(cfg.s3);
		if (problem) {
			showToast(problem, { kind: 'error' });
			return;
		}
		testing = true;
		tested = null;
		try {
			const found = await rpc.backup_s3_probe(s3Args(cfg.s3));
			const n = found.backups;
			tested = `Connected. ${found.place} takes files and holds ${n} backup${n === 1 ? '' : 's'}.`;
		} catch (e) {
			showToast(`Test connection failed: ${errMessage(e)}`, { kind: 'error' });
		} finally {
			testing = false;
		}
	}

	/** Sign in to Google for the job: with the Workspace card's client, or one from a file. */
	async function signInToGoogle(client: {
		fromServer?: string;
		clientId?: string;
		clientSecret?: string;
	}) {
		signingIn = true;
		cancelledSignIn = false;
		tested = null;
		try {
			const ref = cfg.drive.tokenRef || crypto.randomUUID();
			signingRef = ref;
			const signed = await rpc.backup_drive_sign_in({
				tokenRef: ref,
				clientId: client.clientId ?? null,
				clientSecret: client.clientSecret ?? null,
				fromServer: client.fromServer ?? null
			});
			cfg.drive.tokenRef = ref;
			cfg.drive.account = signed.account;
			tested = signed.account ? `Signed in as ${signed.account}.` : 'Signed in.';
		} catch (e) {
			if (!cancelledSignIn) {
				showToast(`Google sign-in failed: ${errMessage(e)}`, { kind: 'error' });
			}
		} finally {
			signingIn = false;
		}
	}

	/** Stop a sign-in that is waiting for the browser. */
	function cancelSignIn() {
		cancelledSignIn = true;
		void rpc.backup_drive_sign_in_cancel({ tokenRef: signingRef }).catch((e: unknown) => {
			showToast(`Couldn't cancel the sign-in: ${errMessage(e)}`, { kind: 'error' });
		});
	}

	async function signInWithFile(event: Event) {
		const input = event.currentTarget as HTMLInputElement;
		const file = input.files?.[0];
		input.value = '';
		if (!file) return;
		const read = readGoogleClientFile(await file.text());
		if ('error' in read) {
			showToast(read.error, { kind: 'error' });
			return;
		}
		await signInToGoogle(read);
	}

	async function testDrive() {
		const problem = driveProblem(cfg.drive);
		if (problem) {
			showToast(problem, { kind: 'error' });
			return;
		}
		testing = true;
		tested = null;
		try {
			const found = await rpc.backup_drive_probe(driveArgs(cfg.drive));
			if (found.account) cfg.drive.account = found.account;
			const n = found.backups;
			tested = `Connected. ${found.place} takes files and holds ${n} backup${n === 1 ? '' : 's'}.`;
		} catch (e) {
			showToast(`Test connection failed: ${errMessage(e)}`, { kind: 'error' });
		} finally {
			testing = false;
		}
	}

	// Sign in whatever the host key, and trust the one the server shows.
	async function testConnection() {
		const problem = sftpProblem(cfg.sftp);
		if (problem) {
			showToast(problem, { kind: 'error' });
			return;
		}
		testing = true;
		tested = null;
		try {
			const s = cfg.sftp;
			const found = await rpc.backup_sftp_probe({
				host: s.host.trim(),
				port: s.port,
				user: s.user.trim(),
				path: s.path.trim(),
				keyFile: s.keyFile.trim(),
				keyPassphraseRef: s.keyPassphraseRef || null
			});
			const changed = s.hostKey.trim() !== '' && s.hostKey.trim() !== found.hostKey;
			s.hostKey = found.hostKey;
			const n = found.backups;
			tested =
				`Connected. ${found.dir} takes files and holds ${n} backup${n === 1 ? '' : 's'}.` +
				(changed ? ' The host key changed, and the job now trusts the new one.' : '');
		} catch (e) {
			showToast(`Test connection failed: ${errMessage(e)}`, { kind: 'error' });
		} finally {
			testing = false;
		}
	}
</script>

{#if serverAdmin || cfg.what === 'server'}
	<label class="field">
		<span class="label">
			What
			<Tooltip
				label="About What"
				text="My data is yours alone, as haruspex-server export-user writes it. The whole server is every user's data and the server's settings, as haruspex-server backup writes it; restore it with haruspex-server restore."
			/>
		</span>
		<select bind:value={cfg.what} aria-label="What to back up">
			<option value="mine">My data</option>
			<option value="server">The whole server</option>
		</select>
	</label>
{/if}

<label class="field">
	<span class="label">
		Save to
		<Tooltip
			label="About Save to"
			text="A folder here (set Backup folder above), a folder on another computer over SFTP, a bucket in S3-compatible storage such as AWS S3, Backblaze B2, Cloudflare R2 or MinIO, or a folder in your Google Drive."
		/>
	</span>
	<select bind:value={cfg.target} aria-label="Save to">
		<option value="folder">A folder here</option>
		<option value="sftp">An SFTP server</option>
		<option value="s3">An S3 bucket</option>
		<option value="drive">Google Drive</option>
	</select>
</label>

{#if cfg.target === 'drive'}
	<div class="remote">
		<label class="field">
			<span class="label">
				Folder
				<Tooltip
					label="About Folder"
					text="A folder at the top of My Drive. Haruspex makes it the first time, and sees only the files it made."
				/>
			</span>
			<input
				type="text"
				bind:value={cfg.drive.folder}
				placeholder={DRIVE_FOLDER}
				aria-label="Drive folder"
			/>
		</label>
		<div class="field">
			<span class="label">
				Google account
				<Tooltip
					label="About Google account"
					text="Signs in with your own Google Cloud client: the Google Workspace card's, or a client JSON file. It asks only for the files Haruspex makes, and the Google Drive API has to be on in that project. The sign-in is kept in the system keychain."
				/>
			</span>
			<span class="row">
				<span class="account">
					{cfg.drive.account || (cfg.drive.tokenRef ? 'Signed in' : 'Not signed in')}
				</span>
				{#if desktop}
					{#if workspaceApp}
						<button
							type="button"
							class="btn"
							onclick={() => void signInToGoogle({ fromServer: workspaceApp })}
							disabled={signingIn || testing}
						>
							{signingIn ? 'Waiting for Google…' : cfg.drive.tokenRef ? 'Sign in again' : 'Sign in'}
						</button>
					{/if}
					<label
						class="btn"
						class:disabled={signingIn || testing}
						title="A Desktop app client's JSON file, from your Google Cloud project's Clients page."
					>
						{workspaceApp
							? 'Use a client file…'
							: signingIn
								? 'Waiting for Google…'
								: 'Sign in with a client file…'}
						<input
							type="file"
							accept=".json,application/json"
							class="hidden"
							onchange={(e) => void signInWithFile(e)}
							disabled={signingIn || testing}
						/>
					</label>
					{#if signingIn}
						<button
							type="button"
							class="btn"
							onclick={cancelSignIn}
							title="Stop waiting for Google's sign-in page."
						>
							Cancel
						</button>
					{/if}
					<button
						type="button"
						class="btn"
						onclick={() => void testDrive()}
						disabled={testing || signingIn || !cfg.drive.tokenRef}
					>
						{testing ? 'Testing…' : 'Test connection'}
					</button>
				{/if}
			</span>
			{#if !desktop}
				<span class="hint">Signing in to Google needs the desktop app.</span>
			{/if}
			{#if tested}<span class="hint">{tested}</span>{/if}
		</div>
	</div>
{/if}

{#if cfg.target === 's3'}
	<div class="remote">
		<label class="field">
			<span class="label">
				Endpoint
				<Tooltip
					label="About Endpoint"
					text="The storage service's address. For AWS, https://s3.<region>.amazonaws.com; for others, the S3 endpoint their console shows."
				/>
			</span>
			<input
				type="text"
				bind:value={cfg.s3.endpoint}
				placeholder="https://s3.us-east-1.amazonaws.com"
				aria-label="Endpoint"
			/>
		</label>
		<div class="grid s3">
			<label class="field">
				<span class="label">Bucket</span>
				<input type="text" bind:value={cfg.s3.bucket} aria-label="Bucket" />
			</label>
			<label class="field">
				<span class="label">
					Region
					<Tooltip
						label="About Region"
						text="The bucket's region, such as eu-west-1. Empty is us-east-1, which most services other than AWS accept."
					/>
				</span>
				<input type="text" bind:value={cfg.s3.region} placeholder="us-east-1" aria-label="Region" />
			</label>
		</div>
		<label class="field">
			<span class="label">
				Folder in the bucket
				<Tooltip
					label="About Folder in the bucket"
					text="What each backup's name starts with, such as haruspex. Empty keeps them at the top of the bucket."
				/>
			</span>
			<input
				type="text"
				bind:value={cfg.s3.prefix}
				placeholder="haruspex"
				aria-label="Folder in the bucket"
			/>
		</label>
		<label class="field">
			<span class="label">
				Access key
				<Tooltip
					label="About Access key"
					text="An access key allowed to list, read, write and delete objects in the bucket. Give Haruspex its own key, limited to this bucket."
				/>
			</span>
			<input type="text" bind:value={cfg.s3.accessKey} aria-label="Access key" />
		</label>
		<label class="field">
			<span class="label">
				Secret key
				<Tooltip
					label="About Secret key"
					text="The access key's secret. It's kept in the system keychain, like the backup passphrase."
				/>
			</span>
			<span class="row">
				<input
					type="password"
					autocomplete="new-password"
					bind:value={secretKey}
					onchange={() => void saveSecretKey()}
					disabled={saving}
					placeholder={cfg.s3.secretKeyRef ? 'Set. Type to change it' : 'Not set'}
					aria-label="Secret key"
				/>
				{#if desktop}
					<button
						type="button"
						class="btn"
						onclick={() => void testBucket()}
						disabled={testing || saving}
					>
						{testing ? 'Testing…' : 'Test connection'}
					</button>
				{/if}
			</span>
			{#if tested}<span class="hint">{tested}</span>{/if}
		</label>
	</div>
{/if}

{#if cfg.target === 'sftp'}
	<div class="remote">
		<div class="grid">
			<label class="field">
				<span class="label">Host</span>
				<input type="text" bind:value={cfg.sftp.host} placeholder="nas.local" aria-label="Host" />
			</label>
			<label class="field port">
				<span class="label">Port</span>
				<input type="number" min="1" max="65535" bind:value={cfg.sftp.port} aria-label="Port" />
			</label>
			<label class="field">
				<span class="label">User</span>
				<input type="text" bind:value={cfg.sftp.user} aria-label="User" />
			</label>
		</div>
		<label class="field">
			<span class="label">
				Folder on the server
				<Tooltip
					label="About Folder on the server"
					text="It has to be there already. A path that doesn't start with / starts in the user's home folder; empty is the home folder itself."
				/>
			</span>
			<input
				type="text"
				bind:value={cfg.sftp.path}
				placeholder="backups/haruspex"
				aria-label="Folder on the server"
			/>
		</label>
		<label class="field">
			<span class="label">
				Key file
				<Tooltip
					label="About Key file"
					text="The private key Haruspex signs in with, such as ~/.ssh/id_ed25519, as a full path. Its public half goes in the server's authorized_keys. Passwords aren't used."
				/>
			</span>
			<span class="row">
				<input
					type="text"
					bind:value={cfg.sftp.keyFile}
					placeholder="/home/you/.ssh/id_ed25519"
					aria-label="Key file"
				/>
				{#if desktop}
					<button type="button" class="btn" onclick={() => void chooseKey()}>Choose…</button>
				{/if}
			</span>
		</label>
		<label class="field">
			<span class="label">
				Key passphrase
				<Tooltip
					label="About Key passphrase"
					text="Only for a key that has one. It's kept in the system keychain, like the backup passphrase."
				/>
			</span>
			<span class="row">
				<input
					type="password"
					autocomplete="new-password"
					bind:value={keyPassphrase}
					onchange={() => void saveKeyPassphrase()}
					disabled={saving}
					placeholder={cfg.sftp.keyPassphraseRef ? 'Set. Type to change it' : 'None'}
					aria-label="Key passphrase"
				/>
				{#if cfg.sftp.keyPassphraseRef}
					<button
						type="button"
						class="btn"
						onclick={() => void removeSecret('keyPassphraseRef')}
						disabled={saving}
					>
						Remove
					</button>
				{/if}
			</span>
		</label>
		<label class="field">
			<span class="label">
				Host key
				<Tooltip
					label="About Host key"
					text="The server's fingerprint the job trusts. A server showing any other is refused. Test connection fills it in; on the server, ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub shows it."
				/>
			</span>
			<span class="row">
				<input
					type="text"
					bind:value={cfg.sftp.hostKey}
					placeholder="SHA256:…"
					aria-label="Host key"
					class:bad={cfg.sftp.hostKey.trim() !== '' && !isHostKey(cfg.sftp.hostKey)}
				/>
				{#if desktop}
					<button
						type="button"
						class="btn"
						onclick={() => void testConnection()}
						disabled={testing || saving}
					>
						{testing ? 'Testing…' : 'Test connection'}
					</button>
				{/if}
			</span>
			{#if tested}<span class="hint">{tested}</span>{/if}
		</label>
	</div>
{/if}

<label class="field">
	<span class="label">
		Passphrase
		<Tooltip
			label="About Passphrase"
			text="Saved secrets, such as API keys, go into each backup sealed with this. Without one they're left out, and you enter them again after a restore. Keep it somewhere safe: it can't be recovered."
		/>
	</span>
	<span class="row">
		<input
			type="password"
			autocomplete="new-password"
			bind:value={passphrase}
			onchange={() => void savePassphrase()}
			disabled={saving}
			placeholder={cfg.passphraseRef ? 'Set. Type to change it' : 'None: secrets are left out'}
			aria-label="Passphrase"
		/>
		{#if cfg.passphraseRef}
			<button
				type="button"
				class="btn"
				onclick={() => {
					passphrase = '';
					cfg.encrypt = false;
					void removeSecret('passphraseRef');
				}}
				disabled={saving}
			>
				Remove
			</button>
		{/if}
	</span>
</label>

{#if cfg.passphraseRef || cfg.encrypt}
	<label class="check">
		<input type="checkbox" bind:checked={cfg.encrypt} disabled={!cfg.passphraseRef} />
		Encrypt the whole backup
		<Tooltip
			label="About Encrypt the whole backup"
			text="Encrypts everything in each backup with the passphrase, not only the saved secrets, before it leaves this computer. Restoring one needs the passphrase. Its name ends in .tar.gz.enc."
		/>
	</label>
{/if}

<label class="field">
	<span class="label">
		Keep
		<Tooltip
			label="About Keep"
			text="How many backups to keep where they go. Each run removes the oldest beyond this, and only files it named."
		/>
	</span>
	<input type="number" min="1" max={KEEP_MAX} step="1" bind:value={cfg.keep} aria-label="Keep" />
</label>

<label class="check">
	<input type="checkbox" bind:checked={cfg.withModels} />
	Include models
	<Tooltip
		label="About Include models"
		text="Models can be downloaded again, so they're left out unless this is on. A server user's backup never holds them."
	/>
</label>

<style>
	.field {
		display: flex;
		flex-direction: column;
		gap: 4px;
		margin-bottom: 12px;
	}

	.label,
	.check {
		display: flex;
		align-items: center;
		gap: 4px;
		font-size: 0.9rem;
	}

	.label {
		font-weight: 600;
	}

	/* At narrow widths a row's button goes under its input, inside the card. */
	.row {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		align-items: center;
	}

	input[type='password'],
	input[type='text'] {
		flex: 1;
		min-width: 8rem;
		max-width: 22rem;
	}

	/* A field's own input, not in a row with a button: as wide as the row ones. */
	.field > input[type='text'] {
		width: 100%;
		box-sizing: border-box;
	}

	select {
		align-self: flex-start;
	}

	.remote {
		margin: 0 0 12px;
		padding: 10px 12px 0;
		border: 1px solid var(--border);
		border-radius: 8px;
	}

	.grid {
		display: grid;
		grid-template-columns: minmax(0, 2fr) 5.5rem minmax(0, 1.5fr);
		gap: 8px;
	}

	.grid.s3 {
		grid-template-columns: minmax(0, 2fr) minmax(0, 1fr);
	}

	.grid input[type='text'],
	.grid input[type='number'] {
		width: 100%;
		min-width: 0;
		max-width: none;
		box-sizing: border-box;
	}

	.account {
		flex: 1;
		min-width: 8rem;
		max-width: 22rem;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.hidden {
		display: none;
	}

	label.btn.disabled {
		opacity: 0.5;
		pointer-events: none;
	}

	.hint {
		color: var(--text-secondary);
		font-size: 0.85rem;
	}

	input.bad {
		border-color: var(--danger, #c0392b);
	}

	input[type='number'] {
		width: 6rem;
	}

	select,
	input[type='text'],
	input[type='number'],
	input[type='password'] {
		padding: 6px 8px;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-input);
		color: var(--text-primary);
		font: inherit;
	}
</style>
