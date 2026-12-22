import { afterEach, describe, expect, it } from 'vitest';
import '#lib/agent/tools/index.ts';
import { registeredToolNames, toolUsesModel } from '#lib/agent/tools/registry.ts';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import {
	WEBVIEW_HOSTED_TOOLS,
	beginHostedTurn,
	desktopTurnOptions,
	hostedTurnContext,
	startHostedTurn,
	type HostedTurnContext
} from './hostedTools.ts';

function context(over: Partial<HostedTurnContext> = {}): HostedTurnContext {
	return {
		workingDir: '/work',
		deepResearch: false,
		filesWrittenThisTurn: new Set(),
		shellMode: false,
		codeMode: false,
		codeAutoApprove: false,
		interactive: true,
		...over
	};
}

function hostedNames(turn: Parameters<typeof desktopTurnOptions>[0]): string[] {
	return (desktopTurnOptions(turn).hostedTools as { function: { name: string } }[]).map(
		(t) => t.function.name
	);
}

afterEach(() => __setTransportRuntimeForTest(null));

describe('WEBVIEW_HOSTED_TOOLS', () => {
	it('names only tools the registry has: a hosted tool with no implementation cannot run', () => {
		const registered = new Set(registeredToolNames());
		const missing = [...WEBVIEW_HOSTED_TOOLS].filter((name) => !registered.has(name));
		expect(missing).toEqual([]);
	});

	it('leaves out the tools that need the TypeScript loop around them', () => {
		expect(WEBVIEW_HOSTED_TOOLS.has('delegate_3d')).toBe(false);
		// The one hosted tool that calls the model does it through a helper that
		// queues for a slot of its own; nothing here needs the turn's.
		const callsModel = [...WEBVIEW_HOSTED_TOOLS].filter(toolUsesModel);
		expect(callsModel).toEqual(['email_summarize_message']);
	});

	it('leaves a tool core runs with no window to core', () => {
		expect(WEBVIEW_HOSTED_TOOLS.has('draw_texture')).toBe(false);
		expect(WEBVIEW_HOSTED_TOOLS.has('make_asset')).toBe(false);
	});
});

describe('desktopTurnOptions', () => {
	it('offers a turn the hosted tools the registry would, and no others', () => {
		const chat = hostedNames({
			messages: [],
			workingDir: '/work',
			interactive: true,
			conversationId: 'c1'
		});
		expect(chat).toContain('propose_job');
		expect(chat.every((name) => WEBVIEW_HOSTED_TOOLS.has(name))).toBe(true);
		// The terminal's picture is for a Shell turn that may act, on a model that sees.
		expect(chat).not.toContain('shell_snapshot');
	});

	it('follows the tab: a terminal capture only for a full-access Shell turn that can see', () => {
		const shell = (codeMode: boolean, visionSupported: boolean) =>
			hostedNames({ messages: [], workingDir: null, shellMode: true, codeMode, visionSupported });
		expect(shell(true, true)).toContain('shell_snapshot');
		expect(shell(true, false)).not.toContain('shell_snapshot');
		expect(shell(false, true)).not.toContain('shell_snapshot');
	});

	it('names no MCP tools when none is switched on, which core reads as none allowed', () => {
		const options = desktopTurnOptions({ messages: [], workingDir: null, interactive: true });
		expect(options.mcpTools).toEqual([]);
		expect(options.backend).toBeNull();
	});
});

describe('a hosted turn', () => {
	it('has its context for as long as it runs', () => {
		const ctx = context();
		const end = beginHostedTurn('s1', ctx);
		expect(hostedTurnContext('s1')).toBe(ctx);
		expect(hostedTurnContext('other')).toBeUndefined();
		end();
		expect(hostedTurnContext('s1')).toBeUndefined();
	});

	it('is not ended by an earlier turn finishing late', () => {
		const endFirst = beginHostedTurn('s1', context());
		const second = context({ workingDir: '/second' });
		beginHostedTurn('s1', second);
		endFirst();
		expect(hostedTurnContext('s1')).toBe(second);
	});

	it("decides nothing from a browser: the tools are the host computer's", () => {
		__setTransportRuntimeForTest('browser');
		const turn = startHostedTurn('s2', { messages: [], workingDir: null }, context());
		expect(turn.desktop).toBeNull();
		expect(hostedTurnContext('s2')).toBeUndefined();
		turn.end();
	});

	it('sends core its options and registers the context in the app', () => {
		__setTransportRuntimeForTest('tauri');
		const ctx = context();
		const turn = startHostedTurn('s3', { messages: [], workingDir: '/work' }, ctx);
		expect(turn.desktop).not.toBeNull();
		expect(hostedTurnContext('s3')).toBe(ctx);
		turn.end();
		expect(hostedTurnContext('s3')).toBeUndefined();
	});
});
