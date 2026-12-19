import { describe, expect, it } from 'vitest';
import type { CatalogEntry } from '#lib/ipc/gen/CatalogEntry.ts';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import { OAUTH_KEY } from './mcpServers.svelte.ts';
import { OWN_APP_KEY } from './mcpOwnApp.ts';
import {
	SIGN_IN_KEYS,
	groupPeers,
	offersEditing,
	scopesFor,
	shareSignIn,
	signInKey,
	suiteMemberIds,
	suiteMembers,
	suiteServers
} from './mcpSuites.ts';

const base = {
	description: 'd',
	homepage: 'https://example.test',
	command: { args: [], env: {}, files: {}, passDisplay: false },
	setup: [],
	companion: null,
	provenance: null,
	blockedVersions: []
};

function member(id: string, read: string, edit?: string): CatalogEntry {
	return {
		...base,
		id,
		name: id.toUpperCase(),
		acquisition: {
			kind: 'remote',
			url: `https://${id}.example.test/mcp`,
			scopes: [read],
			signInFirst: true,
			...(edit ? { editScopes: [edit] } : {})
		},
		defaultTools: ['read']
	} as CatalogEntry;
}

const suite = {
	...base,
	id: 'g',
	name: 'G',
	acquisition: { kind: 'suite', members: ['docs', 'drive', 'gone'] },
	defaultTools: []
} as CatalogEntry;

const docs = member('docs', 'drive.readonly', 'documents');
const drive = member('drive', 'drive.readonly', 'drive');
const tasks = member('tasks', 'tasks.readonly');
const catalog = [suite, docs, drive, tasks];

let n = 0;
const ids = (prefix: string) => `${prefix}-${++n}`;

describe('suites', () => {
	it('lists the members the catalog has, in the card order', () => {
		expect(suiteMembers(suite, catalog).map((e) => e.id)).toEqual(['docs', 'drive']);
		expect([...suiteMemberIds(catalog)]).toEqual(['docs', 'drive', 'gone']);
		expect(suiteMembers(docs, catalog)).toEqual([]);
	});

	it('asks once for every scope the members need, at the access picked', () => {
		expect(scopesFor([docs, drive], 'read')).toEqual(['drive.readonly']);
		expect(scopesFor([docs, drive], 'edit')).toEqual(['documents', 'drive']);
		// A member that can't be edited still reads.
		expect(scopesFor([drive, tasks], 'edit')).toEqual(['drive', 'tasks.readonly']);
		expect(offersEditing([tasks])).toBe(false);
		expect(offersEditing([tasks, drive])).toBe(true);
	});

	it('adds a server per member, sharing one sign-in group and its scopes', () => {
		const added = suiteServers([docs, drive], 'read', ids);
		expect(added.map((c) => c.label)).toEqual(['DOCS', 'DRIVE']);
		expect(new Set(added.map((c) => c.signInGroup)).size).toBe(1);
		expect(added[0].signInGroup).not.toBe(added[0].id);
		expect(added.every((c) => c.oauthScopes?.join() === 'drive.readonly')).toBe(true);
		expect(added[1].source).toEqual({
			kind: 'remote',
			url: 'https://drive.example.test/mcp',
			entryId: 'drive'
		});
		expect(added.every((c) => c.enabled && c.setupComplete)).toBe(true);
		expect(signInKey(added[0])).toBe(added[0].signInGroup);
	});

	it('keeps sign-in keys equal to the stores that own them', () => {
		expect(SIGN_IN_KEYS).toEqual([OAUTH_KEY, OWN_APP_KEY]);
	});
});

describe('one sign-in for a group', () => {
	const [a, b] = suiteServers([docs, drive], 'read', ids);
	const other: McpServerConfig = { ...a, id: 'alone', signInGroup: undefined };

	it('signs every peer in, and says which moved', () => {
		const signedIn = { ...a, storedSecrets: [OWN_APP_KEY, OAUTH_KEY] };
		const peer = { ...b, storedSecrets: ['remoteToken'] };
		const { servers, moved } = shareSignIn([a, peer, other], signedIn);
		expect(servers[0]).toBe(signedIn);
		expect(servers[1].storedSecrets).toEqual(['remoteToken', OWN_APP_KEY, OAUTH_KEY]);
		expect(servers[2]).toBe(other);
		expect(moved.map((c) => c.id)).toEqual([b.id]);
		expect(groupPeers(servers, signedIn).map((c) => c.id)).toEqual([b.id]);
	});

	it('signs every peer out, and leaves an unchanged peer alone', () => {
		const signedOut = { ...a, storedSecrets: [OWN_APP_KEY] };
		const peer = { ...b, storedSecrets: [OWN_APP_KEY, OAUTH_KEY] };
		const { servers, moved } = shareSignIn([a, peer], signedOut);
		expect(servers[1].storedSecrets).toEqual([OWN_APP_KEY]);
		expect(moved).toHaveLength(1);
		expect(shareSignIn(servers, signedOut).moved).toEqual([]);
	});

	it('touches nothing for a server in no group', () => {
		const { servers, moved } = shareSignIn([other, b], { ...other, storedSecrets: [OAUTH_KEY] });
		expect(servers[1]).toBe(b);
		expect(moved).toEqual([]);
		expect(groupPeers([other, b], other)).toEqual([]);
	});
});
