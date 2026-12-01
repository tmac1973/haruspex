import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import type { McpToolDescriptor } from '#lib/ipc/gen/McpToolDescriptor.ts';
import { setMcpServers, updateSettings } from '#lib/stores/settings.ts';
import { registerMcpTools, unregisterMcpServer } from '#lib/agent/tools/mcp.ts';
import {
	allowedMcpServerIds,
	codeSessionMcpServers,
	mcpServerAllowedOnSurface
} from '#lib/agent/tools/_mcpNames.ts';
import { executeTool, getToolSchemas } from '#lib/agent/tools/registry.ts';
import { resolveTurnTools } from '#lib/agent/loop/turnTools.ts';
import { buildSystemPrompt, offeredToolNames } from '#lib/agent/systemPrompt.ts';
import { makeToolContext } from '#lib/testing/toolContext.ts';
import '#lib/helpers/index.ts';
import '#lib/agent/tools/check-3d.ts';

const SRV_CHAT = 'srv-chat';
const SRV_CODE = 'srv-code';
const SRV_SHELL = 'srv-shell';
const SRV_DISABLED = 'srv-off';

function server(id: string, label: string, over: Partial<McpServerConfig> = {}): McpServerConfig {
	return {
		id,
		label,
		enabled: true,
		source: { kind: 'catalog', entryId: id },
		secrets: {},
		toolEnabled: {},
		proxyUse: 'auto',
		setupComplete: true,
		addonProjects: [],
		access: { chat: true, code: true, shell: false },
		...over
	};
}

function descriptor(name: string, readOnly: boolean | null = true): McpToolDescriptor {
	return {
		name,
		title: null,
		description: `Run ${name}`,
		inputSchema: { type: 'object', properties: {} },
		annotations:
			readOnly === null
				? null
				: {
						title: null,
						readOnlyHint: readOnly,
						destructiveHint: !readOnly,
						idempotentHint: null,
						openWorldHint: null
					}
	};
}

const okOutcome = {
	type: 'complete' as const,
	content: [{ type: 'text', text: 'ok' }],
	structuredContent: null,
	isError: false
};

beforeEach(() => {
	vi.mocked(invoke).mockReset();
	vi.mocked(invoke).mockResolvedValue(okOutcome);
	updateSettings({ leanMode: false, deferTools: 'on' });
	setMcpServers([
		server(SRV_CHAT, 'Notion', { access: { chat: true, code: false, shell: false } }),
		server(SRV_CODE, 'Blender', { access: { chat: false, code: true, shell: false } }),
		server(SRV_SHELL, 'Ops', { access: { chat: false, code: false, shell: true } }),
		server(SRV_DISABLED, 'Disabled', {
			enabled: false,
			access: { chat: true, code: true, shell: true }
		})
	]);
	registerMcpTools(SRV_CHAT, 'Notion', [descriptor('read_note', true)], ['read_note']);
	registerMcpTools(
		SRV_CODE,
		'Blender',
		[
			descriptor('list_objects', true),
			descriptor('delete_mesh', false),
			descriptor('unannotated', null)
		],
		['list_objects', 'delete_mesh', 'unannotated']
	);
	registerMcpTools(SRV_SHELL, 'Ops', [descriptor('status', true)], ['status']);
	registerMcpTools(SRV_DISABLED, 'Disabled', [descriptor('ping', true)], ['ping']);
});

afterEach(() => {
	for (const id of [SRV_CHAT, SRV_CODE, SRV_SHELL, SRV_DISABLED]) unregisterMcpServer(id);
	setMcpServers([]);
	updateSettings({ leanMode: false, deferTools: 'auto' });
});

describe('MCP access helpers', () => {
	it('resolves per-surface flags and Code session allowlists with master invariant', () => {
		const chatOnly = server('x', 'X', { access: { chat: true, code: false, shell: false } });
		expect(mcpServerAllowedOnSurface(chatOnly, 'chat')).toBe(true);
		expect(mcpServerAllowedOnSurface(chatOnly, 'code')).toBe(false);
		expect(mcpServerAllowedOnSurface(chatOnly, 'shell')).toBe(false);

		expect(codeSessionMcpServers(null).map((s) => s.id)).toEqual([SRV_CODE]);
		expect(codeSessionMcpServers([SRV_CHAT, SRV_DISABLED]).map((s) => s.id)).toEqual([SRV_CHAT]);
		expect([
			...allowedMcpServerIds({
				interactive: false,
				codeMode: false,
				shellMode: false,
				subtask: false
			})
		]).toEqual([]);
	});
});

describe('surface and session MCP gates (schema + execution)', () => {
	it('Chat offers and executes only servers with access.chat: true', async () => {
		const names = getToolSchemas({ hasWorkingDir: false, interactive: true }).map(
			(s) => s.function.name
		);
		expect(names).toContain(`mcp__${SRV_CHAT}__read_note`);
		expect(names).not.toContain(`mcp__${SRV_CODE}__list_objects`);
		expect(names).not.toContain(`mcp__${SRV_SHELL}__status`);
		expect(names).not.toContain(`mcp__${SRV_DISABLED}__ping`);

		const ok = await executeTool(
			`mcp__${SRV_CHAT}__read_note`,
			{},
			makeToolContext({ interactive: true })
		);
		expect(ok.result).toBe('ok');

		const blocked = await executeTool(
			`mcp__${SRV_CODE}__list_objects`,
			{},
			makeToolContext({ interactive: true })
		);
		expect(blocked.result).toContain('not enabled for Chat');
		expect(blocked.result).toContain('Settings → MCP servers');
		expect(invoke).toHaveBeenCalledTimes(1);
	});

	it('Shell Read-only offers zero MCP tools even when access.shell is true and refuses execution', async () => {
		const names = getToolSchemas({
			hasWorkingDir: false,
			shellMode: true,
			codeMode: false,
			interactive: true
		}).map((s) => s.function.name);
		expect(names.some((n) => n.startsWith('mcp__'))).toBe(false);

		const out = await executeTool(
			`mcp__${SRV_SHELL}__status`,
			{},
			makeToolContext({ shellMode: true, codeMode: false, interactive: true })
		);
		expect(out.result).toContain('Read-only Shell');
		expect(invoke).not.toHaveBeenCalled();
	});

	it('Shell Full Access offers and executes only servers with access.shell: true', async () => {
		const names = getToolSchemas({
			hasWorkingDir: true,
			shellMode: true,
			codeMode: true,
			interactive: true
		}).map((s) => s.function.name);
		expect(names).toContain(`mcp__${SRV_SHELL}__status`);
		expect(names).not.toContain(`mcp__${SRV_CODE}__list_objects`);
		expect(names).not.toContain(`mcp__${SRV_CHAT}__read_note`);

		const ok = await executeTool(
			`mcp__${SRV_SHELL}__status`,
			{},
			makeToolContext({ shellMode: true, codeMode: true, interactive: true })
		);
		expect(ok.result).toBe('ok');

		const blocked = await executeTool(
			`mcp__${SRV_CODE}__list_objects`,
			{},
			makeToolContext({ shellMode: true, codeMode: true, interactive: true })
		);
		expect(blocked.result).toContain('not enabled for Shell');
		expect(blocked.result).toContain('Settings → MCP servers');
		expect(invoke).toHaveBeenCalledTimes(1);
	});

	it('Code tab follows access.code by default and honors per-session codeMcpServers allowlist', async () => {
		const defNames = getToolSchemas({
			hasWorkingDir: true,
			codeMode: true,
			interactive: true,
			codeMcpServers: null
		}).map((s) => s.function.name);
		expect(defNames).toContain(`mcp__${SRV_CODE}__list_objects`);
		expect(defNames).not.toContain(`mcp__${SRV_CHAT}__read_note`);

		// Explicit session allowlist opts in a chat-only server, omits the default code server,
		// and still respects the master-disabled invariant.
		const custom = [SRV_CHAT, SRV_DISABLED];
		const customNames = getToolSchemas({
			hasWorkingDir: true,
			codeMode: true,
			interactive: true,
			codeMcpServers: custom
		}).map((s) => s.function.name);
		expect(customNames).toContain(`mcp__${SRV_CHAT}__read_note`);
		expect(customNames).not.toContain(`mcp__${SRV_CODE}__list_objects`);
		expect(customNames).not.toContain(`mcp__${SRV_DISABLED}__ping`);

		// Mid-session toggle off: execution refuses servers not in codeMcpServers.
		const refused = await executeTool(
			`mcp__${SRV_CODE}__list_objects`,
			{},
			makeToolContext({ codeMode: true, interactive: true, codeMcpServers: custom })
		);
		expect(refused.result).toContain('not enabled for this Code session');
		expect(refused.result).toContain('Extras menu');

		const masterOff = await executeTool(
			`mcp__${SRV_DISABLED}__ping`,
			{},
			makeToolContext({ codeMode: true, interactive: true, codeMcpServers: custom })
		);
		expect(masterOff.result).toContain('switched off');
		expect(invoke).not.toHaveBeenCalled();
	});

	it('Read-only Code session restricts MCP to readOnlyHint: true tools in schemas and execution', async () => {
		const names = getToolSchemas({
			hasWorkingDir: true,
			codeMode: true,
			codeReadOnly: true,
			interactive: true
		}).map((s) => s.function.name);
		expect(names).toContain(`mcp__${SRV_CODE}__list_objects`);
		expect(names).not.toContain(`mcp__${SRV_CODE}__delete_mesh`);
		expect(names).not.toContain(`mcp__${SRV_CODE}__unannotated`);

		const ok = await executeTool(
			`mcp__${SRV_CODE}__list_objects`,
			{},
			makeToolContext({ codeMode: true, codeReadOnly: true, interactive: true })
		);
		expect(ok.result).toBe('ok');

		const refusedWrite = await executeTool(
			`mcp__${SRV_CODE}__delete_mesh`,
			{},
			makeToolContext({ codeMode: true, codeReadOnly: true, interactive: true })
		);
		expect(refusedWrite.result).toContain('read-only');

		const refusedUnannotated = await executeTool(
			`mcp__${SRV_CODE}__unannotated`,
			{},
			makeToolContext({ codeMode: true, codeReadOnly: true, interactive: true })
		);
		expect(refusedUnannotated.result).toContain('read-only');
		expect(invoke).toHaveBeenCalledTimes(1);
	});

	it('Code subtasks exclude MCP (even with allowlist) while helper-backed delegate_3d keeps check_3d', async () => {
		const subNames = getToolSchemas({
			hasWorkingDir: true,
			codeMode: true,
			interactive: true,
			subtask: true
		}).map((s) => s.function.name);
		expect(subNames.some((n) => n.startsWith('mcp__'))).toBe(false);

		const allowSub = getToolSchemas({
			hasWorkingDir: true,
			codeMode: true,
			interactive: true,
			subtask: true,
			subtaskHelpers: ['3d'],
			toolAllowlist: ['check_3d', `mcp__${SRV_CODE}__list_objects`]
		}).map((s) => s.function.name);
		expect(allowSub).toContain('check_3d');
		expect(allowSub).not.toContain(`mcp__${SRV_CODE}__list_objects`);

		const refused = await executeTool(
			`mcp__${SRV_CODE}__list_objects`,
			{},
			makeToolContext({
				codeMode: true,
				interactive: true,
				subtask: { depth: 1 },
				toolAllowlist: new Set([`mcp__${SRV_CODE}__list_objects`])
			})
		);
		expect(refused.result).toContain('delegated subtasks');
		expect(invoke).not.toHaveBeenCalled();
	});

	it('Non-interactive background jobs exclude MCP unless explicitly allowlisted (and still respect master switch)', async () => {
		const bgNames = getToolSchemas({ hasWorkingDir: false, interactive: false }).map(
			(s) => s.function.name
		);
		expect(bgNames.some((n) => n.startsWith('mcp__'))).toBe(false);

		const bgRefused = await executeTool(
			`mcp__${SRV_CHAT}__read_note`,
			{},
			makeToolContext({ interactive: false })
		);
		expect(bgRefused.result).toContain('interactive session');

		const allowNames = getToolSchemas({
			hasWorkingDir: false,
			interactive: false,
			toolAllowlist: [`mcp__${SRV_CHAT}__read_note`, `mcp__${SRV_DISABLED}__ping`]
		}).map((s) => s.function.name);
		expect(allowNames).toContain(`mcp__${SRV_CHAT}__read_note`);
		expect(allowNames).not.toContain(`mcp__${SRV_DISABLED}__ping`);

		const allowOk = await executeTool(
			`mcp__${SRV_CHAT}__read_note`,
			{},
			makeToolContext({
				interactive: false,
				toolAllowlist: new Set([`mcp__${SRV_CHAT}__read_note`])
			})
		);
		expect(allowOk.result).toBe('ok');

		const allowDisabled = await executeTool(
			`mcp__${SRV_DISABLED}__ping`,
			{},
			makeToolContext({
				interactive: false,
				toolAllowlist: new Set([`mcp__${SRV_DISABLED}__ping`])
			})
		);
		expect(allowDisabled.result).toContain('switched off');
	});

	it('filters deferred families and Chat CONNECTED INTEGRATIONS by surface/session access', () => {
		const chatTurn = resolveTurnTools({
			messages: [],
			workingDir: null,
			interactive: true,
			codeMode: false,
			shellMode: false
		});
		const deferredIds = (chatTurn.deferredTools ?? []).map((f) => f.id);
		expect(deferredIds).toContain(`mcp:${SRV_CHAT}`);
		expect(deferredIds).not.toContain(`mcp:${SRV_CODE}`);

		const prompt = buildSystemPrompt(null, {
			deferred: chatTurn.deferredTools,
			offered: offeredToolNames(chatTurn)
		}).content as string;
		expect(prompt).toContain('CONNECTED INTEGRATIONS: Notion');
		expect(prompt).not.toContain('Blender');
		expect(prompt).not.toContain('Ops');
	});
});
