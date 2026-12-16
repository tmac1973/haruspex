/**
 * Typed wrappers over the remote-chat IPC commands.
 *
 * The server is started and stopped from here rather than from Rust's setup,
 * because the frontend owns settings — including the access token, which is
 * minted with Web Crypto and stored alongside every other preference. Rust
 * never generates it, so rotating it is a settings write and a restart.
 */

import { callRpc } from '#lib/ipc/transport.ts';

import type { OwnerAccess } from '#lib/ipc/gen/OwnerAccess.ts';
import type { TrustedHost } from '#lib/ipc/gen/TrustedHost.ts';

/** Guest chat is served on Remote control's server and port (`remote/commands.rs`). */
export interface RemoteConfig {
	token: string;
	/** Who may chat without the link. Changes in place, without a restart. */
	access: OwnerAccess;
}

export interface RemoteStatus {
	running: boolean;
	port: number | null;
	bindAll: boolean;
	sessions: number;
	/** SHA-256 of the HTTPS certificate being served, as a browser shows it. */
	fingerprint: string | null;
}

export async function startRemoteServer(config: RemoteConfig): Promise<RemoteStatus> {
	return callRpc<RemoteStatus>('remote_start', { config });
}

export async function stopRemoteServer(): Promise<RemoteStatus> {
	return callRpc<RemoteStatus>('remote_stop');
}

export async function getRemoteStatus(): Promise<RemoteStatus> {
	return callRpc<RemoteStatus>('remote_status');
}

/** The computers let in without the link, and where each was found (none: not found). */
export async function remoteTrustedHosts(): Promise<TrustedHost[]> {
	return callRpc<TrustedHost[]>('remote_trusted_hosts');
}

export interface RemoteSession {
	sessionId: string;
	/** The name the guest gave, if any. */
	name: string | null;
	conversationId: string;
	/** Seconds since the guest was last seen. */
	idleSecs: number;
	busy: boolean;
}

export async function listRemoteSessions(): Promise<RemoteSession[]> {
	return callRpc<RemoteSession[]>('remote_sessions');
}

/** Throw one guest off, cancelling whatever they had running. */
export async function disconnectRemoteSession(sessionId: string): Promise<void> {
	await callRpc('remote_disconnect', { sessionId });
}

/**
 * The address to put in the shared link, or null on a machine with no route to
 * a network. Null is a real answer worth showing: `localhost` would look like a
 * working link and reach nobody.
 */
export async function getLanAddress(): Promise<string | null> {
	return callRpc<string | null>('remote_lan_address');
}

export interface QrMatrix {
	size: number;
	/** Row-major, `size * size` entries; true is dark. */
	modules: boolean[];
}

export async function getLinkQr(text: string): Promise<QrMatrix> {
	return callRpc<QrMatrix>('remote_link_qr', { text });
}

/**
 * An SVG path covering every dark module — one attribute string rather than
 * a thousand elements, and no markup to inject since it is only ever a `d`.
 */
export function qrPath(qr: QrMatrix): string {
	const parts: string[] = [];
	for (let y = 0; y < qr.size; y++) {
		for (let x = 0; x < qr.size; x++) {
			if (qr.modules[y * qr.size + x]) parts.push(`M${x} ${y}h1v1h-1z`);
		}
	}
	return parts.join('');
}

/**
 * The host name in Settings → Guest chat → Link address, however it was typed
 * (`box.lan`, `https://box.lan:8788/`), or `null` when there is none.
 */
export function linkHostName(raw: string): string | null {
	const text = raw.trim();
	if (!text) return null;
	try {
		const host = new URL(/^[a-z]+:\/\//i.test(text) ? text : `https://${text}`).hostname;
		return host.replace(/\.$/, '') || null;
	} catch {
		return null;
	}
}

/** The link a guest is given: address, port, and the token that opens it. */
export function remoteLink(address: string, port: number, token: string): string {
	return guestLink(`https://${address}:${port}`, token);
}

/** The link a guest is given: the page at `base`, and the token that opens it. */
export function guestLink(base: string, token: string): string {
	return `${base.replace(/\/+$/, '')}/?invite=${encodeURIComponent(token)}`;
}

const LOOPBACK = /^(localhost|127\.\d+\.\d+\.\d+|\[::1\])$/i;

/**
 * Where guests open the page, `https://host:port`, or null with no address.
 *
 * In the window: the link address, else the LAN address, on the server's
 * port. In a browser administering a server, `origin` is its own address,
 * which already reaches the server, through a reverse proxy too: it is
 * used unless it is loopback, and a link address typed as a full URL
 * (`https://chat.example.com`) is kept as typed, port and all.
 */
export function guestBase(
	linkHost: string,
	address: string | null,
	port: number,
	origin: string | null = null
): string | null {
	const typed = linkHost.trim();
	if (origin !== null && /^[a-z]+:\/\//i.test(typed)) {
		try {
			const url = new URL(typed.replace(/^http:\/\//i, 'https://'));
			if (url.hostname) return url.origin;
		} catch {
			// Not a URL: read as a host name below.
		}
	}
	const host = linkHostName(typed);
	if (host) return `https://${host}:${port}`;
	if (origin !== null) {
		try {
			const own = new URL(origin);
			if (!LOOPBACK.test(own.hostname)) return own.origin;
		} catch {
			// Fall back to the LAN address.
		}
	}
	return address ? `https://${address}:${port}` : null;
}

/**
 * Whether a link at `base` goes straight to the server's own `port`, rather
 * than to a reverse proxy in front of it. While the server listens on this
 * computer only, such a link reaches nobody on another device.
 */
export function namesServerPort(base: string | null, port: number): boolean {
	if (!base) return false;
	try {
		return new URL(base).port === String(port);
	} catch {
		return false;
	}
}

/**
 * The port a link at `base` names when it isn't the server's own `port`:
 * most likely a port the server served on before. `null` with no port named,
 * as a reverse proxy's address usually has, or with the server's.
 */
export function otherPortNamed(base: string | null, port: number): string | null {
	if (!base) return null;
	try {
		const named = new URL(base).port;
		return named && named !== String(port) ? named : null;
	} catch {
		return null;
	}
}

/**
 * A URL-safe token with 160 bits of entropy — enough that guessing it is not a
 * strategy, short enough to survive being retyped from a phone screen if the
 * QR code (phase 04) fails someone.
 */
export function generateRemoteToken(): string {
	const bytes = new Uint8Array(20);
	crypto.getRandomValues(bytes);
	const alphabet = 'abcdefghijklmnopqrstuvwxyz0123456789';
	return Array.from(bytes, (b) => alphabet[b % alphabet.length]).join('');
}
