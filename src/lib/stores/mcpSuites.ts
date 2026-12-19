/**
 * Suites: several hosted servers added from one catalog card, with one
 * sign-in between them (Google Workspace, #1605). Each member picked becomes
 * a remote server of its own, with its own tools and row, but all of them
 * share a `signInGroup`: Rust keeps the OAuth client and tokens under that
 * key instead of each server's id (`oauth::Whose::of`), so a sign-in, the
 * user's own app and a sign-out are the whole group's.
 *
 * What this side has to keep in step is the list of sign-in keys in each
 * member's `storedSecrets`, which is how a row knows it is signed in or has
 * an own app.
 */
import type { CatalogEntry } from '#lib/ipc/gen/CatalogEntry.ts';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import { DEFAULT_MCP_ACCESS } from '#lib/stores/settings/defaults.ts';

/** What the sign-in asks for: the members' reading scopes, or their edit ones. */
export type SuiteAccess = 'read' | 'edit';

/**
 * The `storedSecrets` keys a sign-in group shares: the tokens (`OAUTH_KEY`)
 * and the user's own app (`OWN_APP_KEY`). Spelled out here, not imported,
 * since `mcpServers.svelte.ts` imports this module; a test holds them equal.
 */
const OWN_APP = 'oauthClient';
export const SIGN_IN_KEYS: readonly string[] = ['oauth', OWN_APP];

/** The member entries of `suite`, in the card's order, that the catalog has. */
export function suiteMembers(suite: CatalogEntry, catalog: CatalogEntry[]): CatalogEntry[] {
	if (suite.acquisition.kind !== 'suite') return [];
	return suite.acquisition.members.flatMap((id) => catalog.find((e) => e.id === id) ?? []);
}

/**
 * The members a suite's card ticks to begin with: all but the ones it leaves
 * for the user to ask for (Gmail, which reads all your mail).
 */
export function firstPicked(suite: CatalogEntry, catalog: CatalogEntry[]): string[] {
	const unticked = suite.acquisition.kind === 'suite' ? (suite.acquisition.unticked ?? []) : [];
	return suiteMembers(suite, catalog)
		.map((m) => m.id)
		.filter((id) => !unticked.includes(id));
}

/** Ids of every entry some suite adds, which the catalog lists only inside it. */
export function suiteMemberIds(catalog: CatalogEntry[]): Set<string> {
	return new Set(
		catalog.flatMap((e) => (e.acquisition.kind === 'suite' ? e.acquisition.members : []))
	);
}

/** Whether `access` means anything for these members: some can be edited. */
export function offersEditing(members: CatalogEntry[]): boolean {
	return members.some((m) => m.acquisition.kind === 'remote' && !!m.acquisition.editScopes);
}

/**
 * Every scope the members' one sign-in asks for, at `access`. A member that
 * offers no editing asks for its reading scopes either way.
 */
export function scopesFor(members: CatalogEntry[], access: SuiteAccess): string[] {
	const out: string[] = [];
	for (const m of members) {
		if (m.acquisition.kind !== 'remote') continue;
		const wanted =
			access === 'edit' && m.acquisition.editScopes
				? m.acquisition.editScopes
				: (m.acquisition.scopes ?? []);
		for (const s of wanted) if (!out.includes(s)) out.push(s);
	}
	return out;
}

/**
 * The servers to add for `members`: one each, sharing a new sign-in group and
 * the scopes of all of them. Enabled and set up, since there is nothing to
 * install; each shows Sign in until the group has signed in.
 */
export function suiteServers(
	members: CatalogEntry[],
	access: SuiteAccess,
	newId: (prefix: string) => string
): McpServerConfig[] {
	const signInGroup = newId('mcp-group');
	const oauthScopes = scopesFor(members, access);
	return members.flatMap((m) =>
		m.acquisition.kind === 'remote'
			? [
					{
						id: newId('mcp'),
						label: m.name,
						enabled: true,
						addonProjects: [],
						source: { kind: 'remote', url: m.acquisition.url, entryId: m.id },
						secrets: {},
						toolEnabled: {},
						proxyUse: 'auto',
						setupComplete: true,
						access: { ...DEFAULT_MCP_ACCESS },
						signInGroup,
						oauthScopes
					} satisfies McpServerConfig
				]
			: []
	);
}

/**
 * `all` with `members` added. Servers this suite already added keep their
 * sign-in group, and the new ones join it rather than start one of their own:
 * Google ends a whole grant at once, so a second group on the same client
 * would be signed out, unseen, by the first one's Sign out. A new member
 * shows Sign in, which asks for what the group has plus what it needs; the
 * token that brings serves the whole group, so every member's `oauthScopes`
 * grows to match. Its own app is the group's already.
 */
export function addToSuite(
	all: McpServerConfig[],
	suite: CatalogEntry,
	members: CatalogEntry[],
	access: SuiteAccess,
	newId: (prefix: string) => string
): { servers: McpServerConfig[]; added: McpServerConfig[] } {
	const ids = suite.acquisition.kind === 'suite' ? suite.acquisition.members : [];
	const peer = all.find(
		(c) => c.signInGroup && c.source.kind === 'remote' && ids.includes(c.source.entryId ?? '')
	);
	const fresh = suiteServers(members, access, newId);
	if (!peer?.signInGroup) return { servers: [...all, ...fresh], added: fresh };
	const group = peer.signInGroup;
	const scopes = [...(peer.oauthScopes ?? [])];
	for (const s of scopesFor(members, access)) if (!scopes.includes(s)) scopes.push(s);
	const ownApp = (peer.storedSecrets ?? []).filter((k) => k === OWN_APP);
	const added = fresh.map((c) => ({
		...c,
		signInGroup: group,
		oauthScopes: scopes,
		...(ownApp.length > 0 ? { storedSecrets: ownApp } : {})
	}));
	const servers = all.map((c) => (c.signInGroup === group ? { ...c, oauthScopes: scopes } : c));
	return { servers: [...servers, ...added], added };
}

/** The id Rust keeps `config`'s sign-in under: its group's, or its own. */
export function signInKey(config: McpServerConfig): string {
	return config.signInGroup ?? config.id;
}

/** The other servers of `config`'s sign-in group, in `all`. */
export function groupPeers(all: McpServerConfig[], config: McpServerConfig): McpServerConfig[] {
	if (!config.signInGroup) return [];
	return all.filter((c) => c.id !== config.id && c.signInGroup === config.signInGroup);
}

/**
 * `all`, with `changed` in it and every peer of its group given the same
 * sign-in keys: a sign-in, own app or sign-out on one row is all of theirs.
 * The peers whose sign-in state moved are returned too, for the caller to
 * start or stop.
 */
export function shareSignIn(
	all: McpServerConfig[],
	changed: McpServerConfig
): { servers: McpServerConfig[]; moved: McpServerConfig[] } {
	const keys = (c: McpServerConfig) =>
		(c.storedSecrets ?? []).filter((k) => SIGN_IN_KEYS.includes(k));
	const shared = keys(changed);
	const moved: McpServerConfig[] = [];
	const servers = all.map((c) => {
		if (c.id === changed.id) return changed;
		if (!changed.signInGroup || c.signInGroup !== changed.signInGroup) return c;
		const before = keys(c);
		if (before.length === shared.length && before.every((k) => shared.includes(k))) return c;
		const next = {
			...c,
			storedSecrets: [
				...(c.storedSecrets ?? []).filter((k) => !SIGN_IN_KEYS.includes(k)),
				...shared
			]
		};
		moved.push(next);
		return next;
	});
	return { servers, moved };
}
