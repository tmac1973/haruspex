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
	| { status: 'owner' }
	| { status: 'guest'; conversationId: string; allowedTools: string[] };

let roleState = $state<SessionRoleState>(
	isTauriRuntime() ? { status: 'owner' } : { status: 'loading' }
);

export function getSessionRole(): SessionRoleState {
	return roleState;
}

export function isGuestSession(): boolean {
	return roleState.status === 'guest';
}

function parseRolePayload(data: Record<string, unknown>): SessionRoleState {
	if (data.role === 'owner') {
		return { status: 'owner' };
	}
	if (data.role === 'guest' && typeof data.conversation_id === 'string') {
		const allowedTools = Array.isArray(data.allowed_tools)
			? data.allowed_tools.filter((v): v is string => typeof v === 'string')
			: [];
		return {
			status: 'guest',
			conversationId: data.conversation_id,
			allowedTools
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
			roleState = { status: 'unauthenticated', error: 'Invalid or expired access token.' };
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
		roleState = { status: 'owner' };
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
			roleState = { status: 'unauthenticated', error: null };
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
	roleState = isTauriRuntime() ? { status: 'owner' } : { status: 'loading' };
}
