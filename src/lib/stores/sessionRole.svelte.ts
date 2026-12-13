/**
 * Session role resolver for the unified SvelteKit SPA.
 *
 * - On Desktop (`isTauriRuntime()`): always `owner` with zero network calls.
 * - In Remote Browser: queries `GET /api/v1/session` using the `HttpOnly`
 *   session cookie, or exchanges `?invite=<token>` via `POST /api/v1/auth/session`
 *   and strips the token from the address bar.
 */

import { isTauriRuntime } from '#lib/ipc/transport.ts';

export type SessionRoleState =
	| { status: 'loading' }
	| { status: 'unauthenticated'; error: string | null }
	| {
			status: 'owner';
			/** Administers this computer: a device with Settings on a server with no window. */
			admin: boolean;
			/** May change settings: the window, or a device given the Settings scope. */
			settings: boolean;
			/** The paired device this browser signed in as; none on the desktop or a trusted computer. */
			deviceId: string | null;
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
	deviceId: null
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

/** The paired device this browser signed in as, if any. */
export function sessionDeviceId(): string | null {
	return roleState.status === 'owner' ? roleState.deviceId : null;
}

function parseRolePayload(data: Record<string, unknown>): SessionRoleState {
	if (data.role === 'owner') {
		const scopes = (data.scopes ?? {}) as Record<string, unknown>;
		return {
			status: 'owner',
			admin: scopes.admin === true,
			// The server checks every change; an answer without scopes is let try.
			settings: scopes.settings !== false,
			deviceId: typeof data.device_id === 'string' ? data.device_id : null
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
		roleState = { status: 'unauthenticated', error: 'Please enter a token or invite code.' };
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
			roleState = {
				status: 'unauthenticated',
				error: (await errorOf(res)) ?? 'Invalid or expired access token.'
			};
			return false;
		}
		const data = (await res.json()) as Record<string, unknown>;
		roleState = parseRolePayload(data);
		return roleState.status === 'owner' || roleState.status === 'guest';
	} catch (e) {
		roleState = {
			status: 'unauthenticated',
			error: e instanceof Error ? e.message : 'Unable to reach Haruspex server.'
		};
		return false;
	}
}

export async function resolveSessionRole(): Promise<SessionRoleState> {
	if (isTauriRuntime()) {
		roleState = WINDOW_ROLE;
		return roleState;
	}
	if (typeof window !== 'undefined') {
		// eslint-disable-next-line svelte/prefer-svelte-reactivity
		const url = new URL(window.location.href);
		const invite = url.searchParams.get('invite');
		if (invite) {
			url.searchParams.delete('invite');
			window.history.replaceState({}, '', url.pathname + url.search + url.hash);
			await authenticateRemoteToken(invite);
			return roleState;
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
			await authenticateRemoteToken(pair);
			return roleState;
		}
	}
	try {
		const res = await fetch('/api/v1/session', {
			credentials: 'same-origin',
			headers: { 'X-Haruspex': '1' }
		});
		if (!res.ok) {
			// Guest chat full says so; anything else is the sign-in page.
			roleState = {
				status: 'unauthenticated',
				error: res.status === 503 ? await errorOf(res) : null
			};
			return roleState;
		}
		const data = (await res.json()) as Record<string, unknown>;
		roleState = parseRolePayload(data);
		return roleState;
	} catch {
		roleState = { status: 'unauthenticated', error: 'Unable to reach Haruspex server.' };
		return roleState;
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
	await fetch('/api/v1/auth/logout', {
		method: 'POST',
		credentials: 'same-origin',
		headers: { 'X-Haruspex': '1' }
	}).catch(() => {});
	roleState = { status: 'unauthenticated', error: null };
}

export function __resetSessionRoleForTest(): void {
	roleState = isTauriRuntime() ? WINDOW_ROLE : { status: 'loading' };
}
