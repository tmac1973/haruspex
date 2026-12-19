/**
 * A remote server's "own app": an OAuth app the user registered with a
 * service that lets no app register itself (Asana, HubSpot, Box), entered so
 * Haruspex signs in as it. Rust keeps it under the server's `oauthClient`
 * secret (`oauth.rs`); the secret never comes back here, only whether there
 * is one. The config lists the key, so removing the server deletes it.
 */
import { invoke } from '@tauri-apps/api/core';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import type { OwnApp } from '#lib/ipc/gen/OwnApp.ts';
import { signInKey } from '#lib/stores/mcpSuites.ts';

/** The `storedSecrets` key it lives under (`CLIENT_KEY` in Rust). */
export const OWN_APP_KEY = 'oauthClient';

/** The callback port offered first. Clear of every port Haruspex uses. */
export const DEFAULT_OWN_APP_PORT = 53682;

/** The redirect URL the user registers with the service, for this port. */
export function ownAppRedirect(port: number): string {
	return `http://127.0.0.1:${port}/callback`;
}

export function hasOwnApp(config: McpServerConfig): boolean {
	return !!config.storedSecrets?.includes(OWN_APP_KEY);
}

/** The app `config` signs in with: its sign-in group's when it shares one. */
export async function loadOwnApp(config: McpServerConfig): Promise<OwnApp | null> {
	return invoke<OwnApp | null>('mcp_remote_own_app', { id: signInKey(config) });
}

/**
 * Save the user's app and resolve with the config to keep, which lists its
 * key. A blank secret keeps the saved one.
 */
export async function saveOwnApp(
	config: McpServerConfig,
	clientId: string,
	clientSecret: string,
	port: number
): Promise<McpServerConfig> {
	await invoke('mcp_remote_set_own_app', {
		id: signInKey(config),
		clientId,
		clientSecret: clientSecret || null,
		port
	});
	const rest = (config.storedSecrets ?? []).filter((k) => k !== OWN_APP_KEY);
	return { ...config, storedSecrets: [...rest, OWN_APP_KEY] };
}

/** Stop using the user's app. Resolves with the config to keep. */
export async function clearOwnApp(config: McpServerConfig): Promise<McpServerConfig> {
	await invoke('mcp_remote_clear_own_app', { id: signInKey(config) });
	return {
		...config,
		storedSecrets: (config.storedSecrets ?? []).filter((k) => k !== OWN_APP_KEY)
	};
}

/**
 * Where Google makes a client for one person's own account: Personal mode, a
 * desktop client, marked for an AI agent, with the Workspace MCP services on.
 * The catalog's `google` suite links the same page in its setup.
 */
export const GOOGLE_PERSONAL_CLIENT_URL =
	'https://console.cloud.google.com/auth/overview/personal?apis=ws,wsmcp,tasksmcp&clientType=desktop&isAgent=true';

/**
 * Whether `config` signs in at Google, whose own app is a desktop client
 * from a JSON file: any loopback port works, so there is no redirect to
 * register.
 */
export function signsInAtGoogle(config: McpServerConfig): boolean {
	if (config.source.kind !== 'remote') return false;
	try {
		return new URL(config.source.url).host.endsWith('.googleapis.com');
	} catch {
		return false;
	}
}

/**
 * The ID and secret in a client JSON file from the Google Cloud console. A
 * desktop client's sits under `installed`. A web client's, under `web`, can't
 * take a loopback sign-in on a port of its choosing, so it is refused with
 * what to make instead.
 */
export function readGoogleClientFile(
	text: string
): { clientId: string; clientSecret: string } | { error: string } {
	let parsed: unknown;
	try {
		parsed = JSON.parse(text);
	} catch {
		return { error: "That file isn't a Google client JSON file." };
	}
	const file = parsed as Record<string, { client_id?: unknown; client_secret?: unknown }>;
	if (file?.web && !file.installed) {
		return { error: 'That is a web client. Make a Desktop app client and choose its file.' };
	}
	const client = file?.installed;
	if (typeof client?.client_id !== 'string' || !client.client_id) {
		return { error: "That file isn't a Google client JSON file." };
	}
	return {
		clientId: client.client_id,
		clientSecret: typeof client.client_secret === 'string' ? client.client_secret : ''
	};
}
