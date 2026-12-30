<script lang="ts">
	/**
	 * Settings → Users: a server's users, for an admin's browser. Each signs
	 * in with a name and password; admins change settings, the devices and the
	 * users, and get the Shell tab. Changes that take this browser's own
	 * rights away reload the page, so it shows what's left.
	 */
	import { onMount } from 'svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import {
		MIN_PASSWORD_CHARS,
		addUser,
		deployedApps,
		listUsers,
		removeUser,
		setUserAdmin,
		setUserDeploy,
		setUserFolders,
		setUserPassword,
		setUserShell,
		shellOptions,
		type DeletedData,
		type ShellAccess,
		type User
	} from '#lib/owner/users.ts';
	import { appToolchestServer } from '#lib/stores/appToolchest.svelte.ts';
	import { sessionUserId } from '#lib/stores/sessionRole.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';

	let users = $state<User[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let busy = $state(false);

	let adding = $state(false);
	let newName = $state('');
	let newPassword = $state('');
	let newAdmin = $state(false);

	/** The user whose new password is being typed. */
	let resetting = $state<string | null>(null);
	let resetPassword = $state('');
	let removing = $state<User | null>(null);
	/** Whether removing them deletes their data too. */
	let deleteData = $state(false);
	/** Which terminals this server can give; until known, every one. */
	let options = $state({ sandboxed: true, hostAccount: true });
	/** The user whose host account login is being typed. */
	let loginFor = $state<string | null>(null);
	let loginText = $state('');
	/** The user whose extra folders are being edited, one per line. */
	let foldering = $state<string | null>(null);
	let foldersText = $state('');
	let notice = $state<string | null>(null);

	/** App Toolchest is connected, so that deploying is something to allow. */
	const deploys = !!appToolchestServer();
	/** How many apps each user has on it. */
	let apps = $state<Record<string, number>>({});
	/** The user who is about to lose the permission, and their apps with it. */
	let stopping = $state<User | null>(null);

	const me = $derived(sessionUserId());

	onMount(() => {
		void refresh();
		void shellOptions()
			.then((o) => (options = o))
			.catch((e: unknown) => console.warn('Shell options:', errMessage(e)));
	});

	async function refresh(): Promise<void> {
		try {
			users = await listUsers();
			error = null;
			if (deploys) void countApps();
		} catch (e) {
			error = errMessage(e);
		} finally {
			loaded = true;
		}
	}

	async function countApps(): Promise<void> {
		try {
			const counts: Record<string, number> = {};
			for (const { owner } of (await deployedApps()).apps) {
				if (owner) counts[owner] = (counts[owner] ?? 0) + 1;
			}
			apps = counts;
		} catch (e) {
			console.warn('Deployed apps:', errMessage(e));
		}
	}

	/** What becomes of the user's apps when they lose them; null when they have none. */
	function appsStay(user: User): string | null {
		const count = apps[user.id];
		if (!count) return null;
		return count === 1
			? 'Their app stays online and goes to the admins.'
			: `Their ${count} apps stay online and go to the admins.`;
	}

	async function toggleDeploy(user: User, box: HTMLInputElement): Promise<void> {
		const may = box.checked;
		if (!may && apps[user.id]) {
			// Asked first: allowing it again doesn't give the apps back.
			box.checked = true;
			stopping = user;
			return;
		}
		if (!(await act(() => setUserDeploy(user.id, may)))) box.checked = user.mayDeploy;
	}

	function confirmStop(): void {
		const user = stopping!;
		stopping = null;
		void act(() => setUserDeploy(user.id, false));
	}

	/** Run a change; `reload` when it changes what this browser may do. */
	async function act(change: () => Promise<unknown>, reload = false): Promise<boolean> {
		busy = true;
		error = null;
		notice = null;
		try {
			await change();
			if (reload) {
				location.reload();
				return true;
			}
			await refresh();
			return true;
		} catch (e) {
			error = errMessage(e);
			return false;
		} finally {
			busy = false;
		}
	}

	async function add(): Promise<void> {
		// The first user makes this a server with users: this browser's
		// device becomes theirs, which the page only sees after a reload.
		const first = users.length === 0;
		const name = newName.trim();
		if (await act(() => addUser(name, newPassword, newAdmin), first)) {
			adding = false;
			newName = '';
			newPassword = '';
			newAdmin = false;
			notice = `Added ${name}.`;
		}
	}

	async function toggleAdmin(user: User, box: HTMLInputElement): Promise<void> {
		const admin = box.checked;
		if (!(await act(() => setUserAdmin(user.id, admin), user.id === me && !admin))) {
			// The server refused (the last admin): the user didn't change, so
			// nothing re-renders the box. Put it back.
			box.checked = user.admin;
		}
	}

	async function savePassword(user: User): Promise<void> {
		const password = resetPassword;
		if (await act(() => setUserPassword(user.id, password), user.id === me)) {
			resetting = null;
			resetPassword = '';
			notice = `New password for ${user.name}. Their browsers are signed out.`;
		}
	}

	/** A choice of shell; a host account one asks for its login first. */
	async function chooseShell(user: User, box: HTMLSelectElement): Promise<void> {
		const shell = box.value as ShellAccess;
		if (shell === 'host_account') {
			loginFor = user.id;
			loginText = user.hostLogin ?? user.name.toLowerCase();
			return;
		}
		loginFor = null;
		if (!(await act(() => setUserShell(user.id, shell)))) {
			box.value = user.shell;
		}
	}

	async function saveLogin(user: User): Promise<void> {
		const login = loginText.trim();
		if (await act(() => setUserShell(user.id, 'host_account', login))) {
			loginFor = null;
			notice = `${user.name}'s terminal signs in to ${login} on the server.`;
		}
	}

	async function saveFolders(user: User): Promise<void> {
		const folders = foldersText
			.split('\n')
			.map((f) => f.trim())
			.filter(Boolean);
		if (await act(() => setUserFolders(user.id, folders))) {
			foldering = null;
			notice = `Saved ${user.name}'s folders.`;
		}
	}

	function confirmRemove(): void {
		const user = removing!;
		const andData = deleteData;
		removing = null;
		void act(async () => {
			const deleted = await removeUser(user.id, andData);
			if (deleted) notice = deletedNotice(user.name, deleted);
		}, user.id === me);
	}

	function deletedNotice(name: string, deleted: DeletedData): string {
		return deleted.folder
			? `Removed ${name} and deleted their data.`
			: `Removed ${name} and their saved passwords. They had no folder of their own yet.`;
	}
</script>

<section class="settings-section">
	<h3>Users</h3>

	{#if loaded && users.length === 0}
		<p
			class="hint"
			title="From then on everyone signs in with a name and password, and trusted computers get nothing. The first user is an admin and gets the devices added so far, this browser's included."
		>
			Adding a user turns on sign-in for everyone.
		</p>
	{/if}

	{#if users.length > 0}
		<ul class="list">
			{#each users as user (user.id)}
				<li>
					<span class="name">
						{user.name}{#if user.id === me}
							<span class="meta you" title="Changing yourself here applies at once.">(you)</span>
						{/if}
					</span>
					<label
						class="admin"
						title="Admins change settings, the devices and the users, and get the Shell tab. A server keeps at least one."
					>
						<input
							type="checkbox"
							checked={user.admin}
							disabled={busy}
							onchange={(e) => void toggleAdmin(user, e.currentTarget)}
						/>
						Admin
					</label>
					{#if !user.admin}
						<label
							class="admin"
							title="Their Shell tab terminal. Sandboxed sees only their folders; own login signs in to their account on the server over ssh, which asks for its password. Admins' terminals are the server's own account."
						>
							Shell
							<select
								value={loginFor === user.id ? 'host_account' : user.shell}
								disabled={busy}
								onchange={(e) => void chooseShell(user, e.currentTarget)}
							>
								<option value="off">Off</option>
								<option value="sandboxed" disabled={!options.sandboxed}>Sandboxed</option>
								<option value="host_account" disabled={!options.hostAccount}>
									Own login{user.hostLogin ? ` (${user.hostLogin})` : ''}
								</option>
							</select>
						</label>
					{/if}
					{#if deploys && !user.admin}
						<label
							class="admin"
							title="They make and publish apps of their own on App Toolchest. Taken back, their apps stay online and belong to the admins."
						>
							<input
								type="checkbox"
								checked={user.mayDeploy}
								disabled={busy}
								onchange={(e) => void toggleDeploy(user, e.currentTarget)}
							/>
							May deploy
						</label>
					{/if}
					<div class="actions">
						{#if !user.admin}
							<button
								class="btn btn-small"
								title="The server folders they may work in besides their own. Admins work anywhere."
								disabled={busy}
								onclick={() => {
									foldering = foldering === user.id ? null : user.id;
									foldersText = user.workspaceRoots.join('\n');
								}}
							>
								Folders…
							</button>
						{/if}
						<button
							class="btn btn-small"
							title="Give them a new password. Every browser they're signed in on is signed out."
							disabled={busy}
							onclick={() => {
								resetting = resetting === user.id ? null : user.id;
								resetPassword = '';
							}}
						>
							New password…
						</button>
						<button
							class="btn btn-small btn-danger"
							title="Remove them, sign out their browsers and revoke their devices."
							disabled={busy}
							onclick={() => {
								deleteData = false;
								removing = user;
							}}
						>
							Remove
						</button>
					</div>
					{#if loginFor === user.id}
						<form
							class="made reset"
							onsubmit={(e) => {
								e.preventDefault();
								void saveLogin(user);
							}}
						>
							<div class="field">
								<label
									for="user-login-{user.id}"
									title="Their account on the server. Haruspex keeps no password for it."
								>
									Login on the server for {user.name}
								</label>
								<input
									id="user-login-{user.id}"
									maxlength="32"
									autocomplete="off"
									autocapitalize="none"
									spellcheck="false"
									bind:value={loginText}
								/>
							</div>
							<div class="row">
								<button
									class="btn btn-small btn-primary"
									type="submit"
									disabled={busy || !loginText.trim()}
								>
									Save
								</button>
								<button class="btn btn-small" type="button" onclick={() => (loginFor = null)}>
									Cancel
								</button>
							</div>
						</form>
					{/if}
					{#if foldering === user.id}
						<form
							class="made reset"
							onsubmit={(e) => {
								e.preventDefault();
								void saveFolders(user);
							}}
						>
							<div class="field">
								<label
									for="user-folders-{user.id}"
									title="Folders on the server, one per line. Their own folder needs no line."
								>
									More folders for {user.name}
								</label>
								<textarea
									id="user-folders-{user.id}"
									rows="3"
									spellcheck="false"
									placeholder="/srv/shared"
									bind:value={foldersText}></textarea>
							</div>
							<div class="row">
								<button class="btn btn-small btn-primary" type="submit" disabled={busy}>
									Save
								</button>
								<button class="btn btn-small" type="button" onclick={() => (foldering = null)}>
									Cancel
								</button>
							</div>
						</form>
					{/if}
					{#if resetting === user.id}
						<form
							class="made reset"
							onsubmit={(e) => {
								e.preventDefault();
								void savePassword(user);
							}}
						>
							<div class="field">
								<label for="user-reset-{user.id}">New password for {user.name}</label>
								<input
									id="user-reset-{user.id}"
									type="password"
									autocomplete="new-password"
									bind:value={resetPassword}
								/>
							</div>
							<div class="row">
								<button
									class="btn btn-small btn-primary"
									type="submit"
									disabled={busy || resetPassword.length < MIN_PASSWORD_CHARS}
									title="At least {MIN_PASSWORD_CHARS} characters."
								>
									Save
								</button>
								<button class="btn btn-small" type="button" onclick={() => (resetting = null)}>
									Cancel
								</button>
							</div>
						</form>
					{/if}
				</li>
			{/each}
		</ul>
	{/if}

	{#if error}
		<p class="error" role="alert">{error}</p>
	{:else if notice}
		<p class="hint" role="status">{notice}</p>
	{/if}

	{#if adding}
		<form
			class="made"
			onsubmit={(e) => {
				e.preventDefault();
				void add();
			}}
		>
			<div class="field">
				<label for="user-new-name" title="What they sign in with. Case doesn't matter.">Name</label>
				<input
					id="user-new-name"
					maxlength="64"
					autocomplete="off"
					autocapitalize="none"
					spellcheck="false"
					bind:value={newName}
				/>
			</div>
			<div class="field">
				<label for="user-new-password" title="At least {MIN_PASSWORD_CHARS} characters.">
					Password
				</label>
				<input
					id="user-new-password"
					type="password"
					autocomplete="new-password"
					bind:value={newPassword}
				/>
			</div>
			<label
				class="admin"
				title={users.length === 0
					? 'The first user is always an admin.'
					: 'Admins change settings, the devices and the users, and get the Shell tab.'}
			>
				<input
					type="checkbox"
					checked={newAdmin || users.length === 0}
					disabled={users.length === 0}
					onchange={(e) => (newAdmin = e.currentTarget.checked)}
				/>
				Admin
			</label>
			<div class="row">
				<button
					class="btn btn-small btn-primary"
					type="submit"
					disabled={busy || !newName.trim() || newPassword.length < MIN_PASSWORD_CHARS}
				>
					Add user
				</button>
				<button class="btn btn-small" type="button" onclick={() => (adding = false)}>
					Cancel
				</button>
			</div>
		</form>
	{:else if loaded}
		<button class="btn btn-small" disabled={busy} onclick={() => (adding = true)}>
			Add a user…
		</button>
	{/if}
</section>

{#if removing}
	<ConfirmDialog
		open
		title="Remove {removing.name}?"
		message={removing.id === me
			? 'You will be signed out here, and your devices revoked.'
			: ['Their browsers are signed out and their devices revoked.', appsStay(removing)]
					.filter(Boolean)
					.join(' ')}
		confirmLabel={deleteData ? 'Remove and delete' : 'Remove'}
		destructive
		onconfirm={confirmRemove}
		oncancel={() => (removing = null)}
	>
		<label
			class="delete-data"
			title="Their chats, Code sessions, notebooks, jobs, memories, pictures, sounds and saved passwords. Their workspace folder and their apps on App Toolchest stay."
		>
			<input type="checkbox" bind:checked={deleteData} />
			Delete their data too
		</label>
	</ConfirmDialog>
{/if}

{#if stopping}
	<ConfirmDialog
		open
		title="Stop {stopping.name} from deploying?"
		message="{appsStay(stopping)} Allowing it again doesn't give them back."
		confirmLabel="Stop"
		onconfirm={confirmStop}
		oncancel={() => (stopping = null)}
	/>
{/if}

<style>
	.delete-data {
		display: flex;
		align-items: center;
		gap: 6px;
	}

	.list {
		list-style: none;
		margin: 8px 0;
		padding: 0;
	}

	.list li {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 10px;
		padding: 5px 0;
	}

	.reset {
		flex-basis: 100%;
	}

	.name {
		font-weight: 500;
	}

	.meta {
		color: var(--text-secondary);
		font-size: 0.8rem;
	}

	.you {
		margin-left: 0.35em;
	}

	/* Wrap to the next line together, at the right. */
	.actions {
		display: flex;
		flex-wrap: wrap;
		justify-content: flex-end;
		gap: 10px;
		margin-left: auto;
	}

	.admin {
		display: flex;
		align-items: center;
		gap: 4px;
		font-size: 0.85rem;
	}

	.made {
		display: flex;
		flex-direction: column;
		gap: 8px;
		padding: 12px;
		margin: 4px 0 8px;
		border: 1px solid var(--border);
		border-radius: 8px;
	}

	.row {
		display: flex;
		gap: 8px;
		align-items: center;
		flex-wrap: wrap;
	}

	.error {
		color: var(--error, #b42318);
		font-size: 0.85rem;
	}
</style>
