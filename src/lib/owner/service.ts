/**
 * The owner API (Settings → Remote control, plan/archive/remote-api/): bring the
 * server in line with Settings, and manage the devices that may use it.
 *
 * `syncOwnerApi` is idempotent: Rust leaves a server already running as
 * asked alone, so a settings write about something else drops nobody.
 */
import { logDebug } from '#lib/debugLog.ts';
import { callRpc } from '#lib/ipc/transport.ts';
import type { CreatedOwnerClient } from '#lib/ipc/gen/CreatedOwnerClient.ts';
import type { OwnerApiStatus } from '#lib/ipc/gen/OwnerApiStatus.ts';
import type { OwnerClient } from '#lib/ipc/gen/OwnerClient.ts';
import type { Scope } from '#lib/ipc/gen/Scope.ts';
import type { AccessMode } from '#lib/ipc/gen/AccessMode.ts';
import type { TrustedHost } from '#lib/ipc/gen/TrustedHost.ts';
import { getSettings } from '#lib/stores/settings.ts';
import { errMessage } from '#lib/utils/error.ts';

export type { AccessMode, CreatedOwnerClient, OwnerApiStatus, OwnerClient, Scope, TrustedHost };

/**
 * The host in Settings' link address, which the API also accepts as its own
 * name. Reads it as Rust's `owner::trust::link_host` does: `box.lan` with no
 * scheme counts as `https://box.lan`, and the port, a trailing dot and IPv6
 * brackets go.
 */
export function linkHost(base: string): string | null {
	const text = base.trim();
	if (!text) return null;
	try {
		const url = new URL(text.includes('://') ? text : `https://${text}`);
		const host = url.hostname.replace(/\.+$/, '').replace(/^\[(.*)\]$/, '$1');
		return host || null;
	} catch {
		return null;
	}
}

export const ALL_SCOPES: Scope[] = ['read', 'drive', 'approve', 'settings'];

/** What a new device gets unless the owner ticks more: everything but settings. */
export const DEFAULT_SCOPES: Scope[] = ['read', 'drive', 'approve'];

/**
 * Start, restart or stop the server to match Settings. Throws what went wrong.
 * On a server with no window (an administrator's browser) it goes by the saved
 * settings, and a new port or network takes effect just after it answers.
 */
export function applyOwnerApi(): Promise<OwnerApiStatus> {
	const s = getSettings();
	return callRpc<OwnerApiStatus>('owner_api_apply', {
		config: {
			enabled: s.ownerApiEnabled,
			port: s.ownerApiPort,
			bindAll: s.ownerApiBindAll,
			access: {
				mode: s.ownerApiAccess,
				trustedHosts: s.ownerApiTrustedHosts,
				extraHost: linkHost(s.ownerApiLinkBase),
				trustedSettings: s.ownerApiTrustedSettings
			}
		}
	});
}

/** At startup: like `applyOwnerApi`, but a busy port is logged, not fatal. Never rejects. */
export async function syncOwnerApi(): Promise<void> {
	try {
		await applyOwnerApi();
	} catch (e) {
		logDebug('owner', 'could not start the owner API', { error: errMessage(e) });
	}
}

// The wrappers below reject with what went wrong, like `applyOwnerApi`. They
// work in the window, and in a browser that administers a server.

export function ownerApiStatus(): Promise<OwnerApiStatus> {
	return callRpc<OwnerApiStatus>('owner_api_status');
}

export function listOwnerClients(): Promise<OwnerClient[]> {
	return callRpc<OwnerClient[]>('owner_clients_list');
}

/** Add a device; on a server with users it belongs to `userId`. */
export function createOwnerClient(
	name: string,
	scopes: Scope[],
	userId: string | null = null
): Promise<CreatedOwnerClient> {
	return callRpc<CreatedOwnerClient>('owner_client_create', { name, scopes, userId });
}

export function revokeOwnerClient(id: string): Promise<boolean> {
	return callRpc<boolean>('owner_client_revoke', { id });
}

/** A new pairing link for a device; it gets a new token, and the old one stops working. */
export function pairOwnerClient(id: string): Promise<CreatedOwnerClient> {
	return callRpc<CreatedOwnerClient>('owner_client_pair', { id });
}

/** The trusted computers, and the addresses each was found at (none: not found). */
export function ownerTrustedHosts(): Promise<TrustedHost[]> {
	return callRpc<TrustedHost[]>('owner_trusted_hosts');
}

/**
 * The link that pairs a browser: the web client, with the one-time code in
 * the fragment (never sent to a server). `base` is Settings' link address, or
 * the address the API listens on.
 */
export function pairingLink(base: string, code: string): string {
	return `${base.replace(/\/+$/, '')}/#pair=${code}`;
}
