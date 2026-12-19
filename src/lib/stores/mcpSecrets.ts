/**
 * MCP setup secrets (tokens, API keys, a remote server's bearer), kept out of
 * the settings (see `./secrets`).
 *
 * Each is stored under `mcp:<server id>:<key>`; the config keeps an empty
 * value in `secrets` and lists the key in `storedSecrets`. Rust reads them
 * back when it starts the server, runs a setup command or connects — never
 * handing them to the webview.
 */
import { getSettings, setMcpServers } from '#lib/stores/settings.ts';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import { deleteSecret, keepSecret, secretStoreAvailable, setSecret } from '#lib/stores/secrets.ts';
import { SIGN_IN_KEYS, signInKey } from '#lib/stores/mcpSuites.ts';

export function mcpSecretKey(serverId: string, key: string): string {
	return `mcp:${serverId}:${key}`;
}

function withStored(config: McpServerConfig, key: string, stored: boolean): string[] {
	const rest = (config.storedSecrets ?? []).filter((k) => k !== key);
	return stored ? [...rest, key] : rest;
}

/** The config with `value` kept for `key`. An empty value clears it. */
export async function storeMcpSecret(
	config: McpServerConfig,
	key: string,
	value: string
): Promise<McpServerConfig> {
	if (!value) {
		if (config.storedSecrets?.includes(key)) await deleteSecret(mcpSecretKey(config.id, key));
		return {
			...config,
			secrets: { ...config.secrets, [key]: '' },
			storedSecrets: withStored(config, key, false)
		};
	}
	const { inline, ref } = await keepSecret(mcpSecretKey(config.id, key), value);
	return {
		...config,
		secrets: { ...config.secrets, [key]: inline },
		storedSecrets: withStored(config, key, ref !== undefined)
	};
}

/** The `secrets` key prefix for a custom server's environment variables
 *  (`CUSTOM_ENV_PREFIX` in Rust): `env:API_KEY` reaches the server as `API_KEY`. */
export const CUSTOM_ENV_PREFIX = 'env:';

export interface EnvVar {
	name: string;
	value: string;
	/** A variable the server already has. Its name is fixed, and an empty
	 *  value keeps what is stored. */
	kept?: boolean;
}

/** A custom server's variables as edit rows: names only, since the values
 *  never come back to the webview. */
export function customEnvOf(config: McpServerConfig): EnvVar[] {
	return Object.keys(config.secrets)
		.filter((key) => key.startsWith(CUSTOM_ENV_PREFIX))
		.map((key) => ({ name: key.slice(CUSTOM_ENV_PREFIX.length), value: '', kept: true }));
}

/** What is wrong with a custom server's variables, or null. Rows with no
 *  name and no value are ignored. */
export function customEnvProblem(vars: EnvVar[]): string | null {
	const seen = new Set<string>();
	for (const { name, value } of vars) {
		const n = name.trim();
		if (!n && !value) continue;
		if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(n)) return `"${n}" is not a variable name.`;
		if (seen.has(n)) return `${n} is set twice.`;
		seen.add(n);
	}
	return null;
}

/** The config with each variable kept in the secret store. Check
 *  `customEnvProblem` first. */
export async function storeCustomEnv(
	config: McpServerConfig,
	vars: EnvVar[]
): Promise<McpServerConfig> {
	for (const { name, value } of vars) {
		if (!name.trim() || !value) continue;
		config = await storeMcpSecret(config, CUSTOM_ENV_PREFIX + name.trim(), value);
	}
	return config;
}

/** The config with its variables replaced by `vars`: a variable no longer
 *  listed is deleted from the store, and a kept one with no new value stays
 *  as it is. Check `customEnvProblem` first. */
export async function replaceCustomEnv(
	config: McpServerConfig,
	vars: EnvVar[]
): Promise<McpServerConfig> {
	const listed = new Set(
		vars.filter((v) => v.kept || v.value).map(({ name }) => CUSTOM_ENV_PREFIX + name.trim())
	);
	for (const key of Object.keys(config.secrets)) {
		if (key.startsWith(CUSTOM_ENV_PREFIX) && !listed.has(key)) {
			config = await dropMcpSecret(config, key);
		}
	}
	return storeCustomEnv(config, vars);
}

/** The config without `key`, its stored value deleted. */
async function dropMcpSecret(config: McpServerConfig, key: string): Promise<McpServerConfig> {
	if (config.storedSecrets?.includes(key)) await deleteSecret(mcpSecretKey(config.id, key));
	const secrets = { ...config.secrets };
	delete secrets[key];
	return { ...config, secrets, storedSecrets: withStored(config, key, false) };
}

/** Whether `key` has a value, wherever it is kept. */
export function hasMcpSecret(config: McpServerConfig, key: string): boolean {
	return (config.secrets[key] ?? '').trim() !== '' || !!config.storedSecrets?.includes(key);
}

/**
 * Delete every secret a server kept. Called when the server is removed. A
 * sign-in is kept under its group's key when it shares one, and stays while
 * `keepSignIn` says another server of the group still uses it.
 */
export async function forgetMcpSecrets(config: McpServerConfig, keepSignIn = false): Promise<void> {
	for (const key of config.storedSecrets ?? []) {
		const signIn = SIGN_IN_KEYS.includes(key);
		if (signIn && keepSignIn) continue;
		await deleteSecret(mcpSecretKey(signIn ? signInKey(config) : config.id, key));
	}
}

/** Move secrets still inline in the settings into the store. Runs at every
 *  start; a no-op once done or where no store works. */
export async function migrateMcpSecrets(): Promise<void> {
	const pending = getSettings().integrations.mcp.servers.filter((s) =>
		Object.entries(s.secrets).some(([k, v]) => v && !s.storedSecrets?.includes(k))
	);
	if (pending.length === 0 || !(await secretStoreAvailable())) return;

	const moved = new Map<string, Map<string, string>>();
	for (const server of pending) {
		for (const [key, value] of Object.entries(server.secrets)) {
			if (!value || server.storedSecrets?.includes(key)) continue;
			try {
				await setSecret(mcpSecretKey(server.id, key), value);
				if (!moved.has(server.id)) moved.set(server.id, new Map());
				moved.get(server.id)!.set(key, value);
			} catch (e) {
				console.warn(`Could not move an MCP secret for ${server.id} out of the settings:`, e);
			}
		}
	}
	if (moved.size === 0) return;
	setMcpServers(
		getSettings().integrations.mcp.servers.map((server) => {
			const keys = moved.get(server.id);
			if (!keys) return server;
			const secrets = { ...server.secrets };
			const stored = new Set(server.storedSecrets ?? []);
			for (const [key, value] of keys) {
				if (secrets[key] !== value) continue; // edited meanwhile
				secrets[key] = '';
				stored.add(key);
			}
			return { ...server, secrets, storedSecrets: [...stored] };
		})
	);
}
