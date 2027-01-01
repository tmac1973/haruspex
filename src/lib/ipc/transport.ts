import { invoke } from '@tauri-apps/api/core';

/**
 * Thrown when a Desktop-only Tauri Channel command is invoked from a remote
 * browser runtime (all Rust-core turns stream over `EventBus` SSE instead).
 */
export class UnsupportedInBrowserError extends Error {
	constructor(command: string) {
		super(
			`Command "${command}" requires the Desktop Tauri runtime and is unavailable in browser mode.`
		);
		this.name = 'UnsupportedInBrowserError';
	}
}

let runtimeOverride: 'tauri' | 'browser' | null = null;

/** Test seam: force Tauri or Browser transport mode inside Vitest. */
export function __setTransportRuntimeForTest(mode: 'tauri' | 'browser' | null): void {
	runtimeOverride = mode;
}

/** True when executing inside a Tauri Desktop WebView rather than a remote browser. */
export function isTauriRuntime(): boolean {
	if (runtimeOverride !== null) return runtimeOverride === 'tauri';
	if (
		typeof window !== 'undefined' &&
		typeof (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ !== 'undefined'
	) {
		return true;
	}
	// Under Vitest (jsdom), default to Tauri transport so unit tests mocking
	// `@tauri-apps/api/core` `invoke()` keep working unless explicitly testing browser mode.
	return Boolean(import.meta.env?.VITEST);
}

/**
 * A browser on Remote control, as opposed to the window: a server on the
 * computer Haruspex runs on is out of its reach, so calls to one go through
 * that computer. False under Vitest, whose tests stand in for servers with
 * `fetch`.
 */
export function isRemoteBrowser(): boolean {
	if (runtimeOverride !== null) return runtimeOverride === 'browser';
	return typeof window !== 'undefined' && !isTauriRuntime() && !import.meta.env?.VITEST;
}

function postRpc(
	command: string,
	args?: Record<string, unknown>,
	init?: RequestInit
): Promise<Response> {
	return fetch(`/api/v1/rpc/${encodeURIComponent(command)}`, {
		method: 'POST',
		credentials: 'same-origin',
		headers: {
			'Content-Type': 'application/json',
			'X-Haruspex': '1'
		},
		body: JSON.stringify(args ?? {}),
		...init
	});
}

/**
 * Send a browser's command as its page goes away. The browser sees the
 * request through after the page is gone, and nobody is left for its answer.
 */
export function sendRpcLeaving(command: string, args: Record<string, unknown>): void {
	void postRpc(command, args, { keepalive: true }).catch(() => {});
}

/**
 * Execute a typed RPC command over Tauri `invoke()` on Desktop or
 * `POST /api/v1/rpc/{cmd}` (using the `HttpOnly` session cookie) in a Browser.
 */
export async function callRpc<T>(command: string, args?: Record<string, unknown>): Promise<T> {
	if (isTauriRuntime()) {
		return args === undefined ? invoke<T>(command) : invoke<T>(command, args);
	}
	const res = await postRpc(command, args);
	if (!res.ok) {
		let message = `RPC ${command} failed (${res.status})`;
		try {
			const body = (await res.json()) as { error?: string };
			if (typeof body?.error === 'string' && body.error.length > 0) {
				message = body.error;
			}
		} catch {
			// non-JSON error body; keep status message
		}
		throw new Error(message);
	}
	if (res.status === 204) {
		return undefined as T;
	}
	const text = await res.text();
	if (!text) {
		return undefined as T;
	}
	return JSON.parse(text) as T;
}

export type MediaKind = 'img' | 'audio' | 'video' | 'artifact';

const MEDIA_PATH_BY_KIND: Record<MediaKind, string> = {
	img: 'images',
	audio: 'audio',
	video: 'video',
	artifact: 'artifacts'
};

/**
 * Build a media URL that works in both Tauri Desktop (custom URI schemes)
 * and Remote Browser (`/api/v1/media/{kind}/{id}` authenticated via HttpOnly cookie).
 */
export function mediaUrl(kind: MediaKind, id: string): string {
	const encoded = encodeURIComponent(id);
	if (isTauriRuntime()) {
		return `haruspex-${kind}://localhost/${encoded}`;
	}
	return `/api/v1/media/${MEDIA_PATH_BY_KIND[kind]}/${encoded}`;
}
