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

export async function loadOwnApp(serverId: string): Promise<OwnApp | null> {
	return invoke<OwnApp | null>('mcp_remote_own_app', { id: serverId });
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
		id: config.id,
		clientId,
		clientSecret: clientSecret || null,
		port
	});
	const rest = (config.storedSecrets ?? []).filter((k) => k !== OWN_APP_KEY);
	return { ...config, storedSecrets: [...rest, OWN_APP_KEY] };
}

/** Stop using the user's app. Resolves with the config to keep. */
export async function clearOwnApp(config: McpServerConfig): Promise<McpServerConfig> {
	await invoke('mcp_remote_clear_own_app', { id: config.id });
	return {
		...config,
		storedSecrets: (config.storedSecrets ?? []).filter((k) => k !== OWN_APP_KEY)
	};
}
