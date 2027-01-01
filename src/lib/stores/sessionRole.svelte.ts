/**
 * Session role resolver for the unified SvelteKit SPA.
 *
 * - On Desktop (`isTauriRuntime()`): always `owner` with zero network calls.
 * - In Remote Browser: queries `GET /api/v1/session` using the `HttpOnly`
 *   session cookie, or exchanges `?invite=<token>` via `POST /api/v1/auth/session`
 *   and strips the token from the address bar. A pairing link works once, and
 *   a phone opens it again from its history or with Back: a refused one still
 *   lets in a browser that is signed in. On a server with users it signs in
 *   with a name and password (`POST /api/v1/auth/login`).
 */

import { isTauriRuntime } from '#lib/ipc/transport.ts';

export type TerminalAccess = 'own' | 'sandboxed' | 'host_account' | 'off';

export type SessionRoleState =
	| { status: 'loading' }
	| {
			status: 'unauthenticated';
			error: string | null;
			/** The server has users: sign in with a name and password. */
			passwordLogin?: boolean;
	  }
	| {
			status: 'owner';
			/** Administers this computer: a device with Settings on a server with no window. */
			admin: boolean;
			/** May change settings: the window, or a device given the Settings scope. */
			settings: boolean;
			/** The paired device this browser signed in as; none on the desktop or a trusted computer. */
			deviceId: string | null;
			/** The server user this is; none on the desktop or a server with no users. */
			userId: string | null;
			/**
			 * What the Shell tab's terminal runs as: `own` is the server's own
			 * account (the desktop, a server with no users, an admin); a user who
			 * isn't an admin has what Settings → Users gave them.
			 */
			shell: TerminalAccess;
			/**
			 * A server user who isn't an admin: whether Settings → Users lets them
			 * deploy to App Toolchest.
			 */
			mayDeploy: boolean;
			/** A desktop window runs behind this API: false on haruspex-server. */
			hasWindow: boolean;
	  }
	| {
			status: 'guest';
			conversationId: string;
			allowedTools: string[];
			/** The guest-chat guest this is (`guests.rs`); none for a one-chat token. */
			guestId: string | null;
			/** The name the guest gave. */
			name: string | null;
	  };

/** The window: the owner, and no device of its own. */
const WINDOW_ROLE: SessionRoleState = {
	status: 'owner',
	admin: false,
	settings: true,
	deviceId: null,
	userId: null,
	shell: 'own',
	mayDeploy: false,
	hasWindow: true
};

let roleState = $state<SessionRoleState>(isTauriRuntime() ? WINDOW_ROLE : { status: 'loading' });

export function getSessionRole(): SessionRoleState {
	return roleState;
}

export function isGuestSession(): boolean {
	return roleState.status === 'guest';
}

/**
 * A browser that administers a server with no window: it may change every
 * setting and the devices, as the window does on the desktop.
 */
export function isAdminSession(): boolean {
	return roleState.status === 'owner' && roleState.admin;
}

/**
 * Whether this client may change settings. A device paired without the
 * Settings scope may look at them, but the server refuses every change.
 */
export function canChangeSettings(): boolean {
	return roleState.status === 'owner' && roleState.settings;
}

/**
 * A server user who may change only their own settings (Settings → General,
 * their prompts and step limits, skills, memory), not the server's.
 */
export function personalSettingsOnly(): boolean {
	return roleState.status === 'owner' && !roleState.settings && roleState.userId !== null;
}

/** The paired device this browser signed in as, if any. */
export function sessionDeviceId(): string | null {
	return roleState.status === 'owner' ? roleState.deviceId : null;
}

/** The server user this browser is, if the server has users. */
export function sessionUserId(): string | null {
	return roleState.status === 'owner' ? roleState.userId : null;
}

/**
 * Whether this client may have the Shell tab's terminal: the server's own
 * account, or on a server with users, the one Settings → Users gave them.
 */
export function mayUseShell(): boolean {
	return roleState.status === 'owner' && roleState.shell !== 'off';
}

/**
 * Whether this client may have the Shell agent: where its terminal is the
 * server's own account, or a sandboxed one its commands stay in. Never in a
 * terminal that is the user's own login, whose commands would run as them.
 */
export function mayUseShellAgent(): boolean {
	return (
		roleState.status === 'owner' && (roleState.shell === 'own' || roleState.shell === 'sandboxed')
	);
}

/** Whether this is a server user an admin lets deploy to App Toolchest. */
export function isPermittedDeployer(): boolean {
	return roleState.status === 'owner' && roleState.mayDeploy;
}

/** Whether a desktop window runs behind this page, with questions of its own. */
export function hasDesktopWindow(): boolean {
	return roleState.status === 'owner' && roleState.hasWindow;
}

const TERMINAL_ACCESS: readonly TerminalAccess[] = ['own', 'sandboxed', 'host_account', 'off'];

/** An unauthenticated state that keeps whether the server signs in with a password. */
function signedOut(error: string | null, passwordLogin?: boolean): SessionRoleState {
	const known = roleState.status === 'unauthenticated' ? roleState.passwordLogin : undefined;
	return { status: 'unauthenticated', error, passwordLogin: passwordLogin ?? known };
}

function parseRolePayload(data: Record<string, unknown>): SessionRoleState {
	if (data.role === 'owner') {
		const scopes = (data.scopes ?? {}) as Record<string, unknown>;
		return {
			status: 'owner',
			admin: scopes.admin === true,
			// The server checks every change; an answer without scopes is let try.
			settings: scopes.settings !== false,
			deviceId: typeof data.device_id === 'string' ? data.device_id : null,
			userId: typeof data.user_id === 'string' ? data.user_id : null,
			// An older server says nothing: its terminal is its own.
			shell: TERMINAL_ACCESS.includes(data.shell as TerminalAccess)
				? (data.shell as TerminalAccess)
				: 'own',
			mayDeploy: data.may_deploy === true,
			// An older server says nothing: asking it finds out.
			hasWindow: data.window !== false
		};
	}
	if (data.role === 'guest' && typeof data.conversation_id === 'string') {
		const allowedTools = Array.isArray(data.allowed_tools)
			? data.allowed_tools.filter((v): v is string => typeof v === 'string')
			: [];
		return {
			status: 'guest',
			conversationId: data.conversation_id,
			allowedTools,
			guestId: typeof data.guest_id === 'string' ? data.guest_id : null,
			name: typeof data.name === 'string' ? data.name : null
		};
	}
	return { status: 'unauthenticated', error: 'Unrecognized session role' };
}

export async function authenticateRemoteToken(token: string): Promise<boolean> {
	const trimmed = token.trim();
	if (!trimmed) {
		roleState = signedOut('Please enter a token or invite code.');
		return false;
	}
	try {
		const res = await fetch('/api/v1/auth/session', {
			method: 'POST',
			credentials: 'same-origin',
			headers: {
				'Content-Type': 'application/json',
				'X-Haruspex': '1'
			},
			body: JSON.stringify({ token: trimmed })
		});
		if (!res.ok) {
			roleState = signedOut((await errorOf(res)) ?? 'Invalid or expired access token.');
			return false;
		}
		const data = (await res.json()) as Record<string, unknown>;
		roleState = parseRolePayload(data);
		return roleState.status === 'owner' || roleState.status === 'guest';
	} catch (e) {
		roleState = signedOut(e instanceof Error ? e.message : 'Unable to reach Haruspex server.');
		return false;
	}
}

/** Sign in to a server with users. Resolves to whether it worked. */
export async function signInWithPassword(name: string, password: string): Promise<boolean> {
	if (!name.trim() || !password) {
		roleState = signedOut('Enter your name and password.', true);
		return false;
	}
	try {
		const res = await fetch('/api/v1/auth/login', {
			method: 'POST',
			credentials: 'same-origin',
			headers: { 'Content-Type': 'application/json', 'X-Haruspex': '1' },
			body: JSON.stringify({ name: name.trim(), password })
		});
		if (!res.ok) {
			roleState = signedOut((await errorOf(res)) ?? 'Wrong name or password.', true);
			return false;
		}
		roleState = parseRolePayload((await res.json()) as Record<string, unknown>);
		return roleState.status === 'owner';
	} catch (e) {
		roleState = signedOut(
			e instanceof Error ? e.message : 'Unable to reach Haruspex server.',
			true
		);
		return false;
	}
}

/** Why a link's code was refused. Nobody typed it: a "token" says nothing to them. */
function linkRefusal(): { error: string | null } {
	const { error = null } = roleState as { error?: string | null };
	return error === 'Invalid token'
		? { error: 'This link was already used or has expired. Open a new one.' }
		: { error };
}

export async function resolveSessionRole(): Promise<SessionRoleState> {
	if (isTauriRuntime()) {
		roleState = WINDOW_ROLE;
		return roleState;
	}
	/** What the sign-in page says of a link that was refused. */
	let refused: { error: string | null } | null = null;
	if (typeof window !== 'undefined') {
		// eslint-disable-next-line svelte/prefer-svelte-reactivity
		const url = new URL(window.location.href);
		const invite = url.searchParams.get('invite');
		if (invite) {
			url.searchParams.delete('invite');
			window.history.replaceState({}, '', url.pathname + url.search + url.hash);
			if (await authenticateRemoteToken(invite)) return roleState;
			refused = linkRefusal();
		}
		const hash = url.hash.startsWith('#') ? url.hash.slice(1) : url.hash;
		// eslint-disable-next-line svelte/prefer-svelte-reactivity
		const hashParams = new URLSearchParams(hash);
		const pair = hashParams.get('pair');
		if (pair) {
			hashParams.delete('pair');
			const nextHash = hashParams.toString();
			window.history.replaceState(
				{},
				'',
				url.pathname + url.search + (nextHash ? `#${nextHash}` : '')
			);
			if (await authenticateRemoteToken(pair)) return roleState;
			refused = linkRefusal();
		}
	}
	try {
		const res = await fetch('/api/v1/session', {
			credentials: 'same-origin',
			headers: { 'X-Haruspex': '1' }
		});
		if (!res.ok) {
			// Guest chat full says so; anything else is the sign-in page,
			// with a name and password when the server has users.
			const body = (await res.json().catch(() => ({}))) as {
				error?: unknown;
				passwordLogin?: unknown;
			};
			const full =
				res.status === 503 && typeof body.error === 'string' && body.error ? body.error : null;
			roleState = signedOut(refused ? refused.error : full, body.passwordLogin === true);
			return roleState;
		}
		const data = (await res.json()) as Record<string, unknown>;
		roleState = parseRolePayload(data);
		return roleState;
	} catch {
		roleState = signedOut(refused ? refused.error : 'Unable to reach Haruspex server.');
		return roleState;
	}
}

/**
 * Ask again what this browser may do: an admin changed it. Without an answer
 * all stays as it is; the server checks every call anyway.
 */
export async function refreshSessionRole(): Promise<void> {
	if (isTauriRuntime() || roleState.status !== 'owner') return;
	try {
		const res = await fetch('/api/v1/session', {
			credentials: 'same-origin',
			headers: { 'X-Haruspex': '1' }
		});
		if (!res.ok) return;
		const next = parseRolePayload((await res.json()) as Record<string, unknown>);
		// Signed out here meanwhile, the answer is about before.
		if (roleState.status === 'owner' && next.status === 'owner') roleState = next;
	} catch {
		// The next change, or reload, asks again.
	}
}

/** The `error` a refusal's JSON body gives, if any. */
async function errorOf(res: Response): Promise<string | null> {
	try {
		const body = (await res.json()) as { error?: unknown };
		return typeof body.error === 'string' && body.error ? body.error : null;
	} catch {
		return null;
	}
}

/** A guest-chat call that answers with the guest's role (`guest_routes.rs`). */
async function guestCall(path: string, body?: unknown): Promise<void> {
	const res = await fetch(path, {
		method: 'POST',
		credentials: 'same-origin',
		headers: { 'Content-Type': 'application/json', 'X-Haruspex': '1' },
		body: JSON.stringify(body ?? {})
	});
	if (!res.ok) throw new Error((await errorOf(res)) ?? `Request failed (${res.status})`);
	roleState = parseRolePayload((await res.json()) as Record<string, unknown>);
}

/** Start the guest's next chat; the session moves to it. */
export function startGuestNewChat(): Promise<void> {
	return guestCall('/api/v1/guest/new-chat');
}

/** Give the guest's name, for its chats' titles and the owner's list. */
export function setGuestName(name: string): Promise<void> {
	return guestCall('/api/v1/guest/name', { name });
}

export async function logoutRemoteSession(): Promise<void> {
	if (isTauriRuntime()) return;
	// A user signs back in with a password; a device with its token.
	const hadUser = sessionUserId() !== null;
	await fetch('/api/v1/auth/logout', {
		method: 'POST',
		credentials: 'same-origin',
		headers: { 'X-Haruspex': '1' }
	}).catch(() => {});
	roleState = { status: 'unauthenticated', error: null, passwordLogin: hadUser };
}

export function __resetSessionRoleForTest(): void {
	roleState = isTauriRuntime() ? WINDOW_ROLE : { status: 'loading' };
}
