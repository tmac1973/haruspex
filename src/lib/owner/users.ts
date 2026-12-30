/**
 * A server's users, for Settings → Users: commands only haruspex-server
 * answers, and only for an admin (`haruspex-server/src/admin.rs`). The
 * desktop has no users.
 */
import { callRpc } from '#lib/ipc/transport.ts';
import type { DeployedApps } from '#lib/ipc/gen/DeployedApps.ts';
import type { GiveAppArgs } from '#lib/ipc/gen/GiveAppArgs.ts';
import type { User } from '#lib/ipc/gen/User.ts';

export type { User };

/** The shortest password the server takes (`owner::users::MIN_PASSWORD_CHARS`). */
export const MIN_PASSWORD_CHARS = 8;

export function listUsers(): Promise<User[]> {
	return callRpc<User[]>('users_list');
}

/** Add a user. The first one is always an admin, and takes the devices paired before. */
export function addUser(name: string, password: string, admin: boolean): Promise<User> {
	return callRpc<User>('user_add', { name, password, admin });
}

/** Refused when it would leave the server with no admin. */
export function setUserAdmin(id: string, admin: boolean): Promise<User> {
	return callRpc<User>('user_set_admin', { id, admin });
}

/** A new password, which signs out every browser the user had. */
export async function setUserPassword(id: string, password: string): Promise<void> {
	await callRpc<null>('user_set_password', { id, password });
}

/** What deleting a removed user's data took away. */
export interface DeletedData {
	/** Their own folder on the server; false when they had none yet. */
	folder: boolean;
	/** How many saved secrets (passwords, tokens) of theirs were deleted. */
	secrets: number;
}

/**
 * Remove a user, their sign-ins and their devices. Refused for the last
 * admin. With `deleteData`, their folder and saved secrets go too, and the
 * server says what it deleted.
 */
export async function removeUser(id: string, deleteData = false): Promise<DeletedData | null> {
	return await callRpc<DeletedData | null>('user_remove', { id, deleteData });
}

/**
 * The folders on the server a user who isn't an admin may work in beyond
 * their own (`workspaces` in core). Each must exist; the server keeps them
 * canonical.
 */
export function setUserFolders(id: string, folders: string[]): Promise<User> {
	return callRpc<User>('user_set_folders', { id, folders });
}

/** What a user's Shell tab terminal runs as (`ShellAccess` on the server). */
export type ShellAccess = User['shell'];

/**
 * Set what a user's terminal runs as. A `host_account` one needs the login
 * it signs in to over ssh; leave `hostLogin` out to keep the one they have.
 */
export function setUserShell(id: string, shell: ShellAccess, hostLogin?: string): Promise<User> {
	return callRpc<User>('user_set_shell', { id, shell, hostLogin });
}

/**
 * Whether a user who isn't an admin may deploy to App Toolchest. Taken back,
 * their apps are the admins', also when it is given again.
 */
export function setUserDeploy(id: string, mayDeploy: boolean): Promise<User> {
	return callRpc<User>('user_set_deploy', { id, mayDeploy });
}

/** Every app on the connected App Toolchest, and whose it is. */
export function deployedApps(): Promise<DeployedApps> {
	return callRpc<DeployedApps>('deployed_apps');
}

/** Give an app to a user, or without one to the admins. */
export async function giveApp(appId: string, to: string | null): Promise<void> {
	const args: GiveAppArgs = { appId, to };
	await callRpc<null>('deployed_app_give', { ...args });
}

/** Which terminals this server can give: the sandbox needs Linux, a host account ssh and sshd. */
export function shellOptions(): Promise<{ sandboxed: boolean; hostAccount: boolean }> {
	return callRpc('users_shell_options');
}
