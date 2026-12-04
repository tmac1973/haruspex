import { describe, it, expect, vi, beforeEach } from 'vitest';

vi.mock('#lib/ipc/transport.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/ipc/transport.ts')>()),
	isTauriRuntime: () => true
}));
import type { McpApprovalRequest } from '#lib/stores/mcpApproval.svelte.ts';

// The store is module-level $state — re-import fresh per test so a pending
// prompt can't leak between tests.
async function freshStore() {
	return import('#lib/stores/mcpApproval.svelte.ts');
}

const ALWAYS_KEY = 'haruspex.mcp.alwaysAllow';

function request(toolName: string): McpApprovalRequest {
	return {
		serverId: 'srv-1',
		serverLabel: 'GitHub',
		toolName,
		description: null,
		annotations: null,
		args: { repo: 'a/b' }
	};
}

describe('MCP approval prompts', () => {
	beforeEach(() => {
		vi.resetModules();
	});

	it('queues a second overlapping ask behind the first', async () => {
		const { askMcpApproval, getPendingMcpApproval, resolveMcpApproval } = await freshStore();

		const first = askMcpApproval(request('create_issue'));
		const second = askMcpApproval(request('delete_repository'));
		expect(getPendingMcpApproval()!.toolName).toBe('create_issue');
		resolveMcpApproval('allow_once');
		await expect(first).resolves.toBe('allow_once');
		expect(getPendingMcpApproval()!.toolName).toBe('delete_repository');
		resolveMcpApproval('deny');
		await expect(second).resolves.toBe('deny');
		expect(getPendingMcpApproval()).toBeNull();
	});

	it('takes an aborted ask out of the queue as a deny', async () => {
		const { askMcpApproval, getPendingMcpApproval } = await freshStore();
		const ctrl = new AbortController();
		const ask = askMcpApproval(request('create_issue'), ctrl.signal);
		ctrl.abort();
		await expect(ask).resolves.toBe('deny');
		expect(getPendingMcpApproval()).toBeNull();
	});

	it('supports sequential prompts once the previous one resolves', async () => {
		const { askMcpApproval, resolveMcpApproval } = await freshStore();

		const first = askMcpApproval(request('create_issue'));
		resolveMcpApproval('deny');
		await expect(first).resolves.toBe('deny');

		const second = askMcpApproval(request('delete_repository'));
		resolveMcpApproval('allow_always');
		await expect(second).resolves.toBe('allow_always');
	});
});

describe('remembered MCP approvals', () => {
	beforeEach(() => {
		vi.resetModules();
		localStorage.clear();
	});

	async function settingsStore() {
		const state = await import('#lib/stores/settings/state.ts');
		const { defaults } = await import('#lib/stores/settings/defaults.ts');
		state.commit(structuredClone(defaults));
		return state;
	}

	it('keeps an Always allow in settings, where core reads it', async () => {
		const { getSettings } = await settingsStore();
		const { isAlwaysAllowed, rememberAlwaysAllow, forgetServerApprovals } = await freshStore();

		rememberAlwaysAllow('srv-1', 'create_issue');
		rememberAlwaysAllow('srv-1', 'create_issue');

		expect(isAlwaysAllowed('srv-1', 'create_issue')).toBe(true);
		expect(isAlwaysAllowed('srv-1', 'delete_repository')).toBe(false);
		expect(getSettings().integrations.mcp.alwaysAllow).toEqual([
			{ serverId: 'srv-1', toolName: 'create_issue' }
		]);
		forgetServerApprovals('srv-1');
		expect(isAlwaysAllowed('srv-1', 'create_issue')).toBe(false);
	});

	it('moves the ones this window stored itself into settings, once', async () => {
		localStorage.setItem(
			ALWAYS_KEY,
			JSON.stringify([42, null, 'srv-1\u0000create_issue', 'no-separator'])
		);
		await settingsStore();
		const { adoptStoredApprovals, isAlwaysAllowed } = await freshStore();

		adoptStoredApprovals();

		expect(isAlwaysAllowed('srv-1', 'create_issue')).toBe(true);
		expect(localStorage.getItem(ALWAYS_KEY)).toBeNull();
	});

	it.each([
		['corrupt JSON', '{not json'],
		['an object', JSON.stringify({ 'srv-1\u0000create_issue': true })],
		['null', 'null']
	])('reads a stored %s as nothing approved', async (_what, stored) => {
		localStorage.setItem(ALWAYS_KEY, stored);
		await settingsStore();
		const { adoptStoredApprovals, isAlwaysAllowed } = await freshStore();
		adoptStoredApprovals();
		expect(isAlwaysAllowed('srv-1', 'create_issue')).toBe(false);
	});
});
