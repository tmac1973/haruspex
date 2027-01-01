// Email, MCP, DAV, API keys, proxy, and search proxy settings.

import type { EmailAccount } from '#lib/ipc/gen/EmailAccount.ts';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import type { DavAccount } from '#lib/ipc/gen/DavAccount.ts';
import type { ProxyConfig } from '#lib/ipc/gen/ProxyConfig.ts';
import { apiKeyProblem, rememberedApiKey, type ApiKeyProblem } from '#lib/stores/apiKeyMemory.ts';
import {
	type AppSettings,
	type SearchProxyConfig,
	type StoredApiKey
} from '#lib/stores/settings/types.ts';
import { commit, getSettings } from '#lib/stores/settings/state.ts';
import { PAGE_ID } from '#lib/stores/settings/sqliteSync.ts';
import { callRpc, isTauriRuntime } from '#lib/ipc/transport.ts';
import { logDebug } from '#lib/debugLog.ts';
import { errMessage } from '#lib/utils/error.ts';

/**
 * Replace the full list of email accounts. The Settings UI edits a
 * working copy and calls this once on save.
 */
export function setEmailAccounts(accounts: EmailAccount[]): void {
	commit({
		...getSettings(),
		integrations: {
			...getSettings().integrations,
			email: { accounts }
		}
	});
}

/**
 * Whether the email integration should be considered "active" for the
 * purposes of tool visibility. True iff there is at least one account
 * that the user has toggled `enabled`.
 */
export function hasEnabledEmailAccount(): boolean {
	return getSettings().integrations.email.accounts.some((a) => a.enabled);
}

/** An enabled account has Allow sending on. */
export function hasSendableEmailAccount(): boolean {
	return getSettings().integrations.email.accounts.some((a) => a.enabled && a.sendEnabled);
}

/**
 * Replace the full list of MCP servers. Mirrors `setEmailAccounts`: the
 * Settings UI edits a working copy and calls this once on save.
 */
export function setMcpServers(servers: McpServerConfig[]): void {
	commit({
		...getSettings(),
		integrations: {
			...getSettings().integrations,
			mcp: { ...getSettings().integrations.mcp, servers }
		}
	});
	// Core keeps Integrations to the computer, so a browser saves its servers
	// through the host's own command, which keeps catalog and remote servers
	// only and leaves custom ones as the app saved them.
	if (!isTauriRuntime()) {
		mcpSave = mcpSave
			.catch(() => {})
			.then(() => callRpc('mcp_servers_save', { servers, by: PAGE_ID }))
			.then(
				() => undefined,
				(e: unknown) => {
					logDebug('settings', 'Saving MCP servers on the host failed', { error: errMessage(e) });
					throw e;
				}
			);
	}
}

let mcpSave: Promise<void> = Promise.resolve();

/**
 * Resolves once a browser's last change to its MCP servers is saved on the
 * host, and rejects with the host's reason when it was refused. In the
 * window it resolves at once.
 */
export function mcpServersSaved(): Promise<void> {
	return mcpSave;
}

/**
 * Whether any MCP server should be running. Stricter than the email
 * equivalent: a server whose guided setup was abandoned halfway is enabled
 * but not startable, and starting it would fail at spawn on a credential the
 * user was never asked for.
 */
export function hasEnabledMcpServer(): boolean {
	return getSettings().integrations.mcp.servers.some((s) => s.enabled && s.setupComplete);
}

/**
 * The servers that should actually be started, in getSettings() order.
 */
export function startableMcpServers(): McpServerConfig[] {
	return getSettings().integrations.mcp.servers.filter((s) => s.enabled && s.setupComplete);
}

/**
 * Replace the full list of calendar/contacts accounts. Mirrors
 * `setEmailAccounts`.
 */
export function setDavAccounts(accounts: DavAccount[]): void {
	commit({
		...getSettings(),
		integrations: {
			...getSettings().integrations,
			dav: { accounts }
		}
	});
}

/**
 * Whether calendar tools should be visible. True iff an account is enabled and
 * has enough to authenticate — an account missing its password would fail at
 * the first request, and offering a tool that cannot work is worse than not
 * offering it.
 */
export function hasEnabledCalendarAccount(): boolean {
	// `null` means the account has never been checked, and counts as yes: a
	// user who never pressed Check must still get their calendar.
	return enabledDavAccounts().some((a) => a.hasCalendars !== false);
}

/**
 * Whether contact tools should be visible.
 *
 * Separate from the calendar check because an account can serve one protocol
 * and not the other — a calendar-only server must not offer contact tools that
 * can only fail.
 */
export function hasEnabledContactsAccount(): boolean {
	return enabledDavAccounts().some((a) => a.kind !== 'ics' && a.hasContacts !== false);
}

/**
 * The accounts a calendar query should fan out over: switched on, and holding
 * what they need to connect. The secret counts whether it is inline or in the
 * secret store (`passwordRef`) — the usual case since passwords moved there.
 * A calendar link needs nothing but its URL, which is that secret; a Google
 * account, its refresh token.
 */
export function enabledDavAccounts(): DavAccount[] {
	return getSettings().integrations.dav.accounts.filter((a) => {
		const hasSecret = !!(a.password || a.passwordRef);
		if (!a.enabled || !hasSecret) return false;
		// A link or a Google sign-in needs nothing but its secret.
		if (a.kind === 'ics' || a.kind === 'google') return true;
		return !!a.address.trim() && !!a.username.trim();
	});
}

let keyCounter = 0;

/** Generate a stable-enough id for a new key entry. */
function newKeyId(): string {
	keyCounter++;
	return `key_${Date.now().toString(36)}_${keyCounter.toString(36)}`;
}

/** All stored API keys. */
export function getApiKeys(): StoredApiKey[] {
	return getSettings().apiKeys;
}

/** Look up a key's value by id. Returns undefined when not found. */
export function getApiKeyValue(id: string | null | undefined): string | undefined {
	if (!id) return undefined;
	const k = getSettings().apiKeys.find((k) => k.id === id);
	if (!k) return undefined;
	return k.value || (k.stored ? rememberedApiKey(id) : undefined);
}

/**
 * A referenced key that has no value this run because the secret store had
 * none or refused the read, with its name for the error. Null when the key
 * has a value, was never stored, or is not in the list.
 */
export function getApiKeyProblem(
	id: string | null | undefined
): { name: string; problem: ApiKeyProblem } | null {
	if (!id) return null;
	const k = getSettings().apiKeys.find((k) => k.id === id);
	if (!k?.stored || k.value || rememberedApiKey(id) !== undefined) return null;
	const problem = apiKeyProblem(id);
	return problem ? { name: k.name, problem } : null;
}

/** Add a new key and return its id. */
export function addApiKey(name: string, value: string): string {
	const id = newKeyId();
	commit({
		...getSettings(),
		apiKeys: [...getSettings().apiKeys, { id, name: name.trim() || 'Untitled', value }]
	});
	return id;
}

/** Update an existing key's name and/or value. */
export function updateApiKey(
	id: string,
	patch: Partial<Pick<StoredApiKey, 'name' | 'value' | 'stored'>>
): void {
	commit({
		...getSettings(),
		apiKeys: getSettings().apiKeys.map((k) => (k.id === id ? { ...k, ...patch } : k))
	});
}

/** Delete a key. Callers should clear any references to it first. */
export function deleteApiKey(id: string): void {
	commit({
		...getSettings(),
		apiKeys: getSettings().apiKeys.filter((k) => k.id !== id)
	});
}

/**
 * Merge a partial update into the proxy sub-object.
 */
export function updateProxy(partial: Partial<ProxyConfig>): void {
	const current = getSettings().proxy;
	commit({
		...getSettings(),
		proxy: { ...current, ...partial }
	});
}

/** Merge a partial update into the search proxy. */
export function updateSearchProxy(partial: Partial<SearchProxyConfig>): void {
	commit({
		...getSettings(),
		searchProxy: { ...getSettings().searchProxy, ...partial }
	});
}

/**
 * The proxy web search, page fetches and image search use, as the Rust side
 * takes it: the network proxy under `'network'`, otherwise the search proxy's
 * own.
 */
export function getSearchProxy(): ProxyConfig {
	const sp = getSettings().searchProxy;
	if (sp.mode === 'network') return getSettings().proxy;
	return {
		mode: sp.mode === 'manual' ? 'manual' : 'none',
		url: sp.url,
		bypass: sp.bypass,
		passwordRef: sp.passwordRef
	};
}

/** Whether Brave search has a key (kept in the keychain or still in the old field). */
export function hasBraveApiKey(s: AppSettings = getSettings()): boolean {
	return Boolean(s.braveApiKeySaved || s.braveApiKey.trim());
}
