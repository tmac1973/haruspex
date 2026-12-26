import { invoke } from '@tauri-apps/api/core';
import { describe, it, expect, beforeEach, vi, afterEach } from 'vitest';
import type { McpToolDescriptor } from '#lib/ipc/gen/McpToolDescriptor.ts';
import type { McpCallOutcome } from '#lib/ipc/gen/McpCallOutcome.ts';
import type { McpQuestionStep } from '#lib/ipc/gen/McpQuestionStep.ts';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import { setMcpServers } from '#lib/stores/settings.ts';
import { mcpToolName, parseMcpToolName } from './_mcpNames';
import {
	registerMcpTools,
	unregisterMcpServer,
	registeredMcpToolNames,
	MAX_MRTR_ROUNDS,
	MCP_RESULT_MAX_BYTES,
	formatContent,
	imageDataUrl,
	setToolFailureHook
} from './mcp';
import { MAX_PENDING_IMAGES } from './fs-read';
import { isSpillFile } from './_ptyExec';
import { getToolSchemas, executeTool } from './registry';
import {
	forgetAllApprovals,
	forgetServerApprovals,
	getPendingMcpApproval,
	isAlwaysAllowed,
	requiresApproval,
	resolveMcpApproval,
	type McpApprovalChoice
} from '#lib/stores/mcpApproval.svelte.ts';
import {
	cancelUserQuestion,
	getPendingQuestion,
	resolveUserQuestion
} from '#lib/stores/userQuestion.svelte.ts';
import { makeToolContext } from '#lib/testing/toolContext.ts';

const SERVER = 'srv-1';
const OTHER = 'srv-2';

function tool(name: string, over: Partial<McpToolDescriptor> = {}): McpToolDescriptor {
	return {
		name,
		title: null,
		description: `does ${name}`,
		inputSchema: { type: 'object', properties: { q: { type: 'string' } } },
		annotations: {
			title: null,
			readOnlyHint: true,
			destructiveHint: null,
			idempotentHint: null,
			openWorldHint: null
		},
		...over
	};
}

function server(id: string, over: Partial<McpServerConfig> = {}): McpServerConfig {
	return {
		id,
		label: `Server ${id}`,
		enabled: true,
		source: { kind: 'catalog', entryId: 'x' },
		secrets: {},
		toolEnabled: {},
		proxyUse: 'auto',
		setupComplete: true,
		addonProjects: [],
		access: { chat: true, code: true, shell: false },
		...over
	};
}

const ctx = (over: Parameters<typeof makeToolContext>[0] = {}) =>
	makeToolContext({ interactive: true, ...over });

function complete(text: string): McpCallOutcome {
	return {
		type: 'complete',
		content: [{ type: 'text', text }],
		structuredContent: null,
		isError: false
	};
}

/** Answer the approval modal as soon as it appears. */
async function answerApproval(choice: McpApprovalChoice): Promise<void> {
	for (let i = 0; i < 50 && getPendingMcpApproval() === null; i++) {
		await Promise.resolve();
	}
	resolveMcpApproval(choice);
}

beforeEach(() => {
	vi.mocked(invoke).mockReset();
	forgetAllApprovals();
	unregisterMcpServer(SERVER);
	unregisterMcpServer(OTHER);
	setMcpServers([server(SERVER), server(OTHER)]);
});

afterEach(() => {
	unregisterMcpServer(SERVER);
	unregisterMcpServer(OTHER);
	setMcpServers([]);
});

describe('MCP tool naming', () => {
	it('round-trips a name through the prefix', () => {
		const name = mcpToolName(SERVER, 'search');
		expect(name).toBe('mcp__srv-1__search');
		expect(parseMcpToolName(name)).toEqual({ serverId: SERVER, toolName: 'search' });
	});

	it('keeps a tool name that contains the separator intact', () => {
		// A server may legitimately call something `read__file`; splitting on
		// every separator would hand the executor a truncated name.
		const name = mcpToolName(SERVER, 'read__file');
		expect(parseMcpToolName(name)).toEqual({ serverId: SERVER, toolName: 'read__file' });
	});

	it('refuses names that are not ours', () => {
		expect(parseMcpToolName('web_search')).toBeNull();
		expect(parseMcpToolName('mcp__')).toBeNull();
		expect(parseMcpToolName('mcp__srv-1__')).toBeNull();
	});
});

describe('dynamic registration', () => {
	it('keeps two servers exposing the same tool name distinct and callable', async () => {
		registerMcpTools(SERVER, 'One', [tool('search')], ['search']);
		registerMcpTools(OTHER, 'Two', [tool('search')], ['search']);

		const names = registeredMcpToolNames();
		expect(names).toEqual(['mcp__srv-1__search', 'mcp__srv-2__search']);

		vi.mocked(invoke).mockResolvedValue(complete('from one'));
		await executeTool('mcp__srv-1__search', { q: 'x' }, ctx());
		expect(vi.mocked(invoke).mock.calls[0][1]).toMatchObject({ id: SERVER, name: 'search' });

		vi.mocked(invoke).mockResolvedValue(complete('from two'));
		await executeTool('mcp__srv-2__search', { q: 'x' }, ctx());
		expect(vi.mocked(invoke).mock.calls[1][1]).toMatchObject({ id: OTHER, name: 'search' });
	});

	it('unregisters exactly its own server', () => {
		registerMcpTools(SERVER, 'One', [tool('a'), tool('b')], ['a', 'b']);
		registerMcpTools(OTHER, 'Two', [tool('c')], ['c']);
		unregisterMcpServer(SERVER);
		expect(registeredMcpToolNames()).toEqual(['mcp__srv-2__c']);
	});

	it('replaces a previous registration rather than accumulating', () => {
		// A reconnect that discovers a changed tool list must not leave the old
		// names callable.
		registerMcpTools(SERVER, 'One', [tool('old')], ['old']);
		registerMcpTools(SERVER, 'One', [tool('new')], ['new']);
		expect(registeredMcpToolNames()).toEqual(['mcp__srv-1__new']);
	});

	it('exposes the server schema untouched', () => {
		registerMcpTools(SERVER, 'One', [tool('search')], ['search']);
		const schema = getToolSchemas({ hasWorkingDir: false, interactive: true }).find(
			(s) => s.function.name === 'mcp__srv-1__search'
		);
		expect(schema?.function.parameters).toEqual({
			type: 'object',
			properties: { q: { type: 'string' } }
		});
	});
});

describe('per-tool enablement', () => {
	it('exposes the catalog defaults and hides the rest', () => {
		registerMcpTools(SERVER, 'One', [tool('a'), tool('b')], ['a']);
		const names = getToolSchemas({ hasWorkingDir: false, interactive: true }).map(
			(s) => s.function.name
		);
		expect(names).toContain('mcp__srv-1__a');
		expect(names).not.toContain('mcp__srv-1__b');
	});

	it('lets an explicit choice beat the catalog default in both directions', () => {
		registerMcpTools(SERVER, 'One', [tool('a'), tool('b')], ['a']);
		setMcpServers([server(SERVER, { toolEnabled: { a: false, b: true } }), server(OTHER)]);
		const names = getToolSchemas({ hasWorkingDir: false, interactive: true }).map(
			(s) => s.function.name
		);
		expect(names).not.toContain('mcp__srv-1__a');
		expect(names).toContain('mcp__srv-1__b');
	});

	it('offers the same tools in Code mode as in Chat', () => {
		// A configured MCP server is a capability, not a Chat feature: driving
		// Blender or Godot is at least as useful with a repo open. Code mode
		// previously had no MCP branch at all, so every server silently
		// vanished in the Shell tab.
		registerMcpTools(SERVER, 'One', [tool('a'), tool('b')], ['a']);
		const code = getToolSchemas({ hasWorkingDir: true, codeMode: true, interactive: true }).map(
			(s) => s.function.name
		);
		expect(code).toContain('mcp__srv-1__a');
		// And the per-tool switches still decide, exactly as in Chat.
		expect(code).not.toContain('mcp__srv-1__b');
	});

	it('honours an explicit per-tool choice in Code mode too', () => {
		registerMcpTools(SERVER, 'One', [tool('a'), tool('b')], ['a']);
		setMcpServers([server(SERVER, { toolEnabled: { a: false, b: true } }), server(OTHER)]);
		const code = getToolSchemas({ hasWorkingDir: true, codeMode: true, interactive: true }).map(
			(s) => s.function.name
		);
		expect(code).not.toContain('mcp__srv-1__a');
		expect(code).toContain('mcp__srv-1__b');
	});

	it('stays out of plain Shell mode, which is read-only by design', () => {
		// Code mode off in the Shell tab is a deliberately narrow assistant;
		// this is the one surface MCP should not appear on.
		registerMcpTools(SERVER, 'One', [tool('a')], ['a']);
		const shell = getToolSchemas({ hasWorkingDir: true, shellMode: true, interactive: true }).map(
			(s) => s.function.name
		);
		expect(shell).not.toContain('mcp__srv-1__a');
	});

	it('refuses a disabled tool at execution, not just in the schema', async () => {
		// The gate that actually protects the user: executeTool resolves names
		// against the FULL registry, so a small model can emit a call it was
		// never offered.
		registerMcpTools(SERVER, 'One', [tool('a'), tool('b')], ['a']);
		const out = await executeTool('mcp__srv-1__b', {}, ctx());
		expect(out.result).toContain('switched off');
		expect(invoke).not.toHaveBeenCalled();
	});

	it('withdraws every tool when its server is disabled', async () => {
		registerMcpTools(SERVER, 'One', [tool('a')], ['a']);
		setMcpServers([server(SERVER, { enabled: false }), server(OTHER)]);
		const names = getToolSchemas({ hasWorkingDir: false }).map((s) => s.function.name);
		expect(names).not.toContain('mcp__srv-1__a');
		const out = await executeTool('mcp__srv-1__a', {}, ctx());
		expect(out.result).toContain('switched off');
	});

	it('withdraws every tool when setup was never finished', async () => {
		registerMcpTools(SERVER, 'One', [tool('a')], ['a']);
		setMcpServers([server(SERVER, { setupComplete: false }), server(OTHER)]);
		const out = await executeTool('mcp__srv-1__a', {}, ctx());
		expect(out.result).toContain('switched off');
	});
});

describe('the approval decision rule', () => {
	it('runs a declared read-only tool without asking', () => {
		expect(
			requiresApproval({
				title: null,
				readOnlyHint: true,
				destructiveHint: null,
				idempotentHint: null,
				openWorldHint: null
			})
		).toBe(false);
	});

	it('prompts for anything that is not declared read-only', () => {
		expect(
			requiresApproval({
				title: null,
				readOnlyHint: false,
				destructiveHint: null,
				idempotentHint: null,
				openWorldHint: null
			})
		).toBe(true);
		expect(
			requiresApproval({
				title: null,
				readOnlyHint: null,
				destructiveHint: true,
				idempotentHint: null,
				openWorldHint: null
			})
		).toBe(true);
	});

	it('prompts when the server said nothing at all', () => {
		// The load-bearing case. MCP servers are arbitrary third-party programs;
		// the absence of a claim about safety is not a claim of safety, and
		// defaulting to "harmless" would put the least-documented servers on the
		// most permissive path.
		expect(requiresApproval(null)).toBe(true);
		expect(requiresApproval(undefined)).toBe(true);
	});
});

describe('approval flow', () => {
	const writeTool = tool('create_issue', {
		annotations: {
			title: null,
			readOnlyHint: false,
			destructiveHint: null,
			idempotentHint: null,
			openWorldHint: null
		}
	});

	it('does not prompt for a read-only tool', async () => {
		registerMcpTools(SERVER, 'One', [tool('search')], ['search']);
		vi.mocked(invoke).mockResolvedValue(complete('ok'));
		const out = await executeTool('mcp__srv-1__search', {}, ctx());
		expect(getPendingMcpApproval()).toBeNull();
		expect(out.result).toBe('ok');
	});

	it('opens a page on this computer without asking, and asks for any other', async () => {
		const navigate = tool('browser_navigate', {
			inputSchema: { type: 'object', properties: { url: { type: 'string' } } },
			annotations: {
				title: null,
				readOnlyHint: false,
				destructiveHint: true,
				idempotentHint: null,
				openWorldHint: true
			}
		});
		registerMcpTools(SERVER, 'Browser', [navigate], ['browser_navigate']);
		vi.mocked(invoke).mockResolvedValue(complete('ok'));
		const local = await executeTool(
			'mcp__srv-1__browser_navigate',
			{ url: 'http://localhost:8123/index.html' },
			ctx()
		);
		expect(local.result).toBe('ok');

		const running = executeTool(
			'mcp__srv-1__browser_navigate',
			{ url: 'https://example.com/' },
			ctx()
		);
		await answerApproval('deny');
		expect((await running).result).toContain('declined');
	});

	it('runs the call once allowed', async () => {
		registerMcpTools(SERVER, 'One', [writeTool], ['create_issue']);
		vi.mocked(invoke).mockResolvedValue(complete('created'));
		const own = ctx({ turnSessionId: 'c1' });
		const running = executeTool('mcp__srv-1__create_issue', { title: 'x' }, own);
		await vi.waitFor(() => expect(getPendingMcpApproval()?.sessionId).toBe('c1'));
		await answerApproval('allow_once');
		expect((await running).result).toBe('created');
	});

	it("gives the turn's slot back before it asks", async () => {
		registerMcpTools(SERVER, 'One', [writeTool], ['create_issue']);
		vi.mocked(invoke).mockResolvedValue(complete('created'));
		const releaseSlot = vi.fn(() => expect(getPendingMcpApproval()).toBeNull());
		const running = executeTool('mcp__srv-1__create_issue', {}, { ...ctx(), releaseSlot });
		await answerApproval('allow_once');
		await running;
		expect(releaseSlot).toHaveBeenCalledTimes(1);
	});

	it('returns a denial the model can act on rather than throwing', async () => {
		registerMcpTools(SERVER, 'One', [writeTool], ['create_issue']);
		const running = executeTool('mcp__srv-1__create_issue', {}, ctx());
		await answerApproval('deny');
		const out = await running;
		expect(out.result).toContain('declined');
		expect(out.result).toContain('Do not retry');
		expect(invoke).not.toHaveBeenCalled();
	});

	it('remembers "always" and does not prompt a second time', async () => {
		registerMcpTools(SERVER, 'One', [writeTool], ['create_issue']);
		vi.mocked(invoke).mockResolvedValue(complete('created'));

		const first = executeTool('mcp__srv-1__create_issue', {}, ctx());
		await answerApproval('allow_always');
		await first;
		expect(isAlwaysAllowed(SERVER, 'create_issue')).toBe(true);

		const second = await executeTool('mcp__srv-1__create_issue', {}, ctx());
		expect(getPendingMcpApproval()).toBeNull();
		expect(second.result).toBe('created');
	});

	it('scopes "always" to one tool on one server', async () => {
		registerMcpTools(SERVER, 'One', [writeTool], ['create_issue']);
		vi.mocked(invoke).mockResolvedValue(complete('created'));
		const first = executeTool('mcp__srv-1__create_issue', {}, ctx());
		await answerApproval('allow_always');
		await first;

		// Approving create_issue says nothing about another tool, or about the
		// same tool name on a different server.
		expect(isAlwaysAllowed(SERVER, 'delete_repo')).toBe(false);
		expect(isAlwaysAllowed(OTHER, 'create_issue')).toBe(false);
	});

	it('forgets a server’s approvals when it is removed', async () => {
		registerMcpTools(SERVER, 'One', [writeTool], ['create_issue']);
		vi.mocked(invoke).mockResolvedValue(complete('created'));
		const first = executeTool('mcp__srv-1__create_issue', {}, ctx());
		await answerApproval('allow_always');
		await first;

		// A reinstall can bring back the same id with a different toolset; it
		// must not inherit approvals the user gave the old one.
		forgetServerApprovals(SERVER);
		expect(isAlwaysAllowed(SERVER, 'create_issue')).toBe(false);
	});
});

describe('multi round-trip requests', () => {
	const askingTool = tool('plan', {
		annotations: {
			title: null,
			readOnlyHint: true,
			destructiveHint: null,
			idempotentHint: null,
			openWorldHint: null
		}
	});

	const REQUEST = {
		key: 'q1',
		method: 'elicitation/create',
		payload: { method: 'elicitation/create', params: { message: 'Which project?' } },
		fieldOrder: ['project']
	};
	const ACCEPTED = { action: 'accept', content: { project: 'haruspex' } };

	function inputRequired(state: string): McpCallOutcome {
		return { type: 'inputRequired', requests: [REQUEST], requestState: state };
	}

	/** What core answers `mcp_question_next` with, given the answers so far. */
	type Next = (answers: string[]) => McpQuestionStep;
	const asked = (question: string, more: Record<string, unknown> = {}): McpQuestionStep => ({
		type: 'ask',
		question: { session_id: '', question, options: [], asked_by: 'One', ...more }
	});
	const oneQuestion: Next = (answers) =>
		answers.length === 0 ? asked('Which project?') : { type: 'done', response: ACCEPTED };

	/** The server's replies in turn, the last one again and again, and core's steps. */
	function serve(outcomes: McpCallOutcome[], next: Next = oneQuestion) {
		registerMcpTools(SERVER, 'One', [askingTool], ['plan']);
		let round = 0;
		vi.mocked(invoke).mockImplementation(async (cmd, args) => {
			if (cmd === 'mcp_call_tool') return outcomes[Math.min(round++, outcomes.length - 1)];
			if (cmd === 'mcp_question_next') return next([...(args as { answers: string[] }).answers]);
			throw new Error(`unexpected ${cmd}`);
		});
	}
	const sent = (command: string) =>
		vi
			.mocked(invoke)
			.mock.calls.filter(([cmd]) => cmd === command)
			.map(([, args]) => args as Record<string, unknown>);
	const plan = (over: Parameters<typeof ctx>[0]) => executeTool('mcp__srv-1__plan', {}, ctx(over));

	it('asks the user and retries with the answer', async () => {
		serve([inputRequired('state-1'), complete('done')]);
		const askUser = vi.fn().mockResolvedValue({ kind: 'freeText', text: 'haruspex' });
		const out = await plan({ interactive: true, askUser });

		expect(askUser).toHaveBeenCalledTimes(1);
		expect(askUser.mock.calls[0][0]).toMatchObject({ question: 'Which project?', askedBy: 'One' });
		expect(sent('mcp_question_next').at(-1)).toEqual({
			request: REQUEST,
			server: 'One',
			answers: ['haruspex']
		});
		const calls = sent('mcp_call_tool');
		expect(calls.map((c) => c.canAsk)).toEqual([true, true]);
		expect(calls[1]).toMatchObject({
			requestState: 'state-1',
			inputResponses: { q1: ACCEPTED }
		});
		expect(out.result).toBe('done');
	});

	/** Run the asking tool as a turn this window started, up to its question. */
	async function askedHere(over: Parameters<typeof ctx>[0], next?: Next) {
		serve([inputRequired('state-1'), complete('done')], next);
		const run = plan(over);
		await vi.waitFor(() => expect(getPendingQuestion()).not.toBeNull());
		return { run, question: getPendingQuestion() };
	}

	it('shows the question in this window and retries with the answer', async () => {
		const releaseSlot = vi.fn();
		const { run, question } = await askedHere({ turnSessionId: 'chat-1', releaseSlot });
		expect(question).toEqual({
			question: 'Which project?',
			options: [],
			askedBy: 'One',
			chatId: 'chat-1'
		});
		expect(releaseSlot).toHaveBeenCalled();

		resolveUserQuestion({ kind: 'freeText', text: 'haruspex' });
		expect((await run).result).toBe('done');
		expect(getPendingQuestion()).toBeNull();
		expect(sent('mcp_call_tool')[1]).toMatchObject({ inputResponses: { q1: ACCEPTED } });
	});

	it('names the Code session that asks', async () => {
		const { run, question } = await askedHere({ codeSessionId: 'code-1', turnSessionId: 'code-1' });
		expect(question).toMatchObject({ sessionId: 'code-1' });
		expect(question?.chatId).toBeUndefined();
		resolveUserQuestion({ kind: 'freeText', text: 'x' });
		await run;
	});

	it('asks as many questions as core has, each with all the answers before it', async () => {
		const colours = { options: ['Red', 'Blue'], multi_select: true, decline: "Don't answer" };
		const { run } = await askedHere({ turnSessionId: 'chat-1' }, (answers) =>
			answers.length === 0
				? asked('Title:')
				: answers.length === 1
					? asked('Colours:', colours)
					: { type: 'done', response: { action: 'accept', content: { answers } } }
		);
		resolveUserQuestion({ kind: 'freeText', text: 'Crash' });
		await vi.waitFor(() => expect(getPendingQuestion()?.question).toBe('Colours:'));
		expect(getPendingQuestion()).toMatchObject({
			options: [{ label: 'Red' }, { label: 'Blue' }],
			allowMultiple: true,
			decline: "Don't answer",
			chatId: 'chat-1'
		});
		resolveUserQuestion({ kind: 'selected', labels: ['Red', 'Blue'] });
		await run;
		expect(sent('mcp_call_tool')[1]).toMatchObject({
			inputResponses: { q1: { action: 'accept', content: { answers: ['Crash', 'Red, Blue'] } } }
		});
	});

	it('stops the turn when the user closes the question, and sends the server nothing', async () => {
		const stopTurn = vi.fn();
		const { run } = await askedHere({ turnSessionId: 'chat-1', stopTurn });
		cancelUserQuestion();
		await expect(run).rejects.toThrow('Aborted');
		expect(stopTurn).toHaveBeenCalledTimes(1);
		expect(sent('mcp_call_tool')).toHaveLength(1);
	});

	it('takes the question down when the turn stops', async () => {
		const stop = new AbortController();
		const stopTurn = vi.fn();
		const { run } = await askedHere({ turnSessionId: 'chat-1', signal: stop.signal, stopTurn });
		stop.abort();
		await expect(run).rejects.toThrow('Aborted');
		expect(getPendingQuestion()).toBeNull();
		expect(stopTurn).not.toHaveBeenCalled();
		expect(sent('mcp_call_tool')).toHaveLength(1);
	});

	it('tells the model when what the server wants is no question', async () => {
		serve([inputRequired('state-1')], () => {
			throw "asked for roots/list, which Haruspex doesn't offer servers.";
		});
		const out = await plan({ turnSessionId: 'chat-1' });
		expect(out.result).toContain('plan asked for roots/list');
		expect(getPendingQuestion()).toBeNull();
	});

	it('fails cleanly with nobody present rather than hanging', async () => {
		// A scheduled or background run has no one to answer. Blocking there is
		// the failure ask_user_question already refuses to have.
		serve([inputRequired('state-1')]);
		const out = await plan({
			interactive: false,
			toolAllowlist: new Set(['mcp__srv-1__plan'])
		});
		expect(out.result).toContain('nobody is available');
		expect(getPendingQuestion()).toBeNull();
		// The server was told so, and nobody made up a question from its form.
		expect(sent('mcp_call_tool').map((c) => c.canAsk)).toEqual([false]);
		expect(sent('mcp_question_next')).toEqual([]);
	});

	it('bounds the round trips', async () => {
		// A server that keeps asking is broken, not interactive, and every round
		// is another modal in front of the user.
		serve([inputRequired('state-n')]);
		const askUser = vi.fn().mockResolvedValue({ kind: 'freeText', text: 'x' });
		const out = await plan({ interactive: true, askUser });

		expect(sent('mcp_call_tool')).toHaveLength(MAX_MRTR_ROUNDS);
		expect(out.result).toContain('misbehaving');
	});
});

describe('result formatting', () => {
	it('passes text blocks through', () => {
		expect(
			formatContent(
				{
					type: 'complete',
					content: [
						{ type: 'text', text: 'a' },
						{ type: 'text', text: 'b' }
					],
					structuredContent: null,
					isError: false
				},
				'x'
			)
		).toBe('a\nb');
	});

	it('names non-text content instead of dumping it', () => {
		// A screenshot-returning tool would otherwise flood the context with
		// base64 and blow the budget in one call.
		const out = formatContent(
			{
				type: 'complete',
				content: [{ type: 'image', data: 'AAAA...', mimeType: 'image/png' }],
				structuredContent: null,
				isError: false
			},
			'shot'
		);
		expect(out).toBe('[image content omitted]');
		expect(out).not.toContain('AAAA');
	});

	it('reads an image block as a data URL, and nothing else as one', () => {
		expect(imageDataUrl({ type: 'image', data: 'AAAA', mimeType: 'image/png' })).toBe(
			'data:image/png;base64,AAAA'
		);
		expect(imageDataUrl({ type: 'image', data: 'AAAA', mimeType: 'text/html' })).toBeNull();
		expect(imageDataUrl({ type: 'image', data: '', mimeType: 'image/png' })).toBeNull();
		expect(imageDataUrl({ type: 'text', text: 'x' })).toBeNull();
	});

	it("marks the server's own failure as an error", () => {
		const out = formatContent(
			{
				type: 'complete',
				content: [{ type: 'text', text: 'repo not found' }],
				structuredContent: null,
				isError: true
			},
			'get_repo'
		);
		expect(out).toContain('repo not found');
		expect(out.toLowerCase()).toContain('error');
	});

	it('says so when a tool returns nothing', () => {
		const out = formatContent(
			{ type: 'complete', content: [], structuredContent: null, isError: false },
			'quiet'
		);
		expect(out).toContain('returned nothing');
	});
});

describe('images a tool returns', () => {
	function shot(): McpCallOutcome {
		return {
			type: 'complete',
			content: [
				{ type: 'text', text: 'Took a screenshot' },
				{ type: 'image', data: 'AAAA', mimeType: 'image/png' }
			],
			structuredContent: null,
			isError: false
		};
	}

	beforeEach(() => {
		registerMcpTools(SERVER, 'One', [tool('screenshot')], ['screenshot']);
		vi.mocked(invoke).mockResolvedValue(shot());
	});

	it('hands the picture to the model and shows the user the same one', async () => {
		const c = ctx();
		const out = await executeTool('mcp__srv-1__screenshot', {}, c);
		expect(c.pendingImages.map((i) => i.dataUrl)).toEqual(['data:image/png;base64,AAAA']);
		expect(out.thumbDataUrl).toBe('data:image/png;base64,AAAA');
		expect(out.result).toContain('Took a screenshot');
		expect(out.result).toContain('image attached');
		expect(out.result).not.toContain('AAAA');
	});

	it("says it left the picture out for a model that can't read images", async () => {
		const c = ctx({ visionSupported: false });
		const out = await executeTool('mcp__srv-1__screenshot', {}, c);
		expect(c.pendingImages).toEqual([]);
		expect(out.thumbDataUrl).toBeUndefined();
		expect(out.result).toContain("can't read images");
	});

	it('counts against the same per-turn budget as a screen capture', async () => {
		const full = Array.from({ length: MAX_PENDING_IMAGES }, (_, i) => ({
			path: `p${i}`,
			dataUrl: 'data:image/png;base64,B'
		}));
		const c = ctx({ pendingImages: full });
		const out = await executeTool('mcp__srv-1__screenshot', {}, c);
		expect(c.pendingImages).toHaveLength(MAX_PENDING_IMAGES);
		expect(out.result).toContain('too many images');
	});
});

describe('large results', () => {
	const big = `first line\n${'x'.repeat(200)}\n`.repeat(400) + 'last line';

	beforeEach(() => {
		registerMcpTools(SERVER, 'One', [tool('snapshot')], ['snapshot']);
		vi.mocked(invoke).mockImplementation(async (cmd: string) =>
			cmd === 'code_write_overflow' ? '/tmp/haruspex-run-output-1.txt' : complete(big)
		);
	});

	it('passes a result under the cap through whole', async () => {
		vi.mocked(invoke).mockResolvedValue(complete('small'));
		const out = await executeTool('mcp__srv-1__snapshot', {}, ctx());
		expect(out.result).toBe('small');
	});

	it('keeps the head and tail, with a hint to ask for less', async () => {
		const out = await executeTool('mcp__srv-1__snapshot', {}, ctx());
		expect(new TextEncoder().encode(out.result).length).toBeLessThan(MCP_RESULT_MAX_BYTES + 1024);
		expect(out.result.startsWith('first line')).toBe(true);
		expect(out.result.endsWith('last line')).toBe(true);
		expect(out.result).toContain('Call the tool again for a narrower part');
	});

	it('names no spill file when the model has nothing to read it with', async () => {
		const out = await executeTool('mcp__srv-1__snapshot', {}, ctx());
		expect(out.result).not.toContain('fs_read_text');
		expect(invoke).not.toHaveBeenCalledWith('code_write_overflow', expect.anything());
	});

	it('saves the full result where the model can read it back', async () => {
		const out = await executeTool('mcp__srv-1__snapshot', {}, ctx({ workingDir: '/w' }));
		expect(invoke).toHaveBeenCalledWith('code_write_overflow', { content: big });
		expect(out.result).toContain('saved to /tmp/haruspex-run-output-1.txt');
		expect(isSpillFile('/tmp/haruspex-run-output-1.txt')).toBe(true);
	});

	it("leaves the server's own error text whole", async () => {
		vi.mocked(invoke).mockResolvedValue({ ...complete(big), isError: true });
		const out = await executeTool('mcp__srv-1__snapshot', {}, ctx());
		expect(out.result).not.toContain('middle truncated');
	});
});

describe('failure handling', () => {
	it('tells the server store a call failed, so a companion can be re-probed', async () => {
		// A failed call is the strongest available signal that a companion
		// application has dropped, and re-probing there is what turns "it
		// failed" into "Blender is not running".
		const seen: string[] = [];
		setToolFailureHook((id) => seen.push(id));
		registerMcpTools(SERVER, 'One', [tool('search')], ['search']);
		vi.mocked(invoke).mockRejectedValue('boom');
		await executeTool('mcp__srv-1__search', {}, ctx());
		expect(seen).toEqual([SERVER]);
		setToolFailureHook(null);
	});

	it('fires the hook on a call that returns an error result too', async () => {
		// Godot's bridge reports a missing editor as a finished call with
		// isError set, so the server answering says nothing about the
		// companion. The re-probe is read-only, so a needless one costs little.
		const seen: string[] = [];
		setToolFailureHook((id) => seen.push(id));
		registerMcpTools(SERVER, 'One', [tool('search')], ['search']);
		vi.mocked(invoke).mockResolvedValue({
			type: 'complete',
			content: [{ type: 'text', text: 'not found' }],
			structuredContent: null,
			isError: true
		});
		await executeTool('mcp__srv-1__search', {}, ctx());
		expect(seen).toEqual([SERVER]);
		setToolFailureHook(null);
	});

	it('turns a transport failure into a tool error, not an exception', async () => {
		registerMcpTools(SERVER, 'One', [tool('search')], ['search']);
		vi.mocked(invoke).mockRejectedValue('server is not connected');
		const out = await executeTool('mcp__srv-1__search', {}, ctx());
		expect(out.result).toContain('not connected');
	});

	it('says a tool is gone when its server stopped mid-turn', async () => {
		registerMcpTools(SERVER, 'One', [tool('search')], ['search']);
		setMcpServers([server(SERVER), server(OTHER)]);
		// The registry entry survives long enough for the model to call it, but
		// the descriptor is gone.
		unregisterMcpServer(SERVER);
		const out = await executeTool('mcp__srv-1__search', {}, ctx());
		expect(out.result).toContain('Unknown tool');
	});
});

describe('a named Playwright screenshot', () => {
	const screenshot = tool('browser_take_screenshot', {
		inputSchema: {
			type: 'object',
			properties: { type: { type: 'string' }, filename: { type: 'string' } }
		}
	});
	const shot: McpCallOutcome = {
		type: 'complete',
		content: [
			{ type: 'text', text: '### Result\n- [Screenshot of viewport](.playwright-mcp/page.png)' },
			{ type: 'image', data: btoa('png bytes'), mimeType: 'image/png' }
		],
		structuredContent: null,
		isError: false
	};

	it('goes out without the name, so the picture comes back to the model', async () => {
		registerMcpTools(SERVER, 'Browser', [screenshot], ['browser_take_screenshot']);
		vi.mocked(invoke).mockResolvedValue(shot);
		const c = ctx();
		const out = await executeTool(
			'mcp__srv-1__browser_take_screenshot',
			{ type: 'png', filename: 'shots/day.png' },
			c
		);
		expect(vi.mocked(invoke).mock.calls[0][1]).toMatchObject({ arguments: { type: 'png' } });
		expect(c.pendingImages).toHaveLength(1);
		// Chat with no folder has nowhere to save it.
		expect(out.result).toContain('Not saved as shots/day.png: There is no folder to save into.');
	});

	it('leaves an unnamed one and other tools alone', async () => {
		registerMcpTools(SERVER, 'Browser', [screenshot], ['browser_take_screenshot']);
		vi.mocked(invoke).mockResolvedValue(shot);
		const out = await executeTool('mcp__srv-1__browser_take_screenshot', { type: 'png' }, ctx());
		expect(vi.mocked(invoke).mock.calls[0][1]).toMatchObject({ arguments: { type: 'png' } });
		expect(out.result).not.toContain('saved');
	});
});

describe('a file Playwright saves by name', () => {
	const evaluate = tool('browser_evaluate', {
		inputSchema: {
			type: 'object',
			properties: { function: { type: 'string' }, filename: { type: 'string' } }
		}
	});
	const STAGED = '.haruspex-saves/0123456789abcdef0123456789abcdef/frames.json';

	/** Answer each command as Rust would; the server links the name it was sent. */
	function serve(stage: string | null = STAGED) {
		vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => {
			if (cmd === 'mcp_saved_file_stage') return stage;
			if (cmd === 'mcp_call_tool') {
				const sent = (args as { arguments: { filename?: string } }).arguments;
				return complete(`### Result\n- [Result](${sent.filename})`);
			}
			return undefined;
		});
	}
	const calls = (cmd: string) =>
		vi
			.mocked(invoke)
			.mock.calls.filter(([c]) => c === cmd)
			.map(([, a]) => a as Record<string, unknown>);

	it("is saved into the Code session's project, not the server's folder", async () => {
		registerMcpTools(SERVER, 'Browser', [evaluate], ['browser_evaluate']);
		serve();
		const out = await executeTool(
			'mcp__srv-1__browser_evaluate',
			{ function: '() => 1', filename: 'out/frames.json' },
			ctx({ codeSessionId: 'code-1', workingDir: '/proj' })
		);
		expect(calls('mcp_saved_file_stage')[0]).toEqual({ id: SERVER, filename: 'out/frames.json' });
		expect(calls('mcp_call_tool')[0].arguments).toEqual({
			function: '() => 1',
			filename: STAGED
		});
		expect(calls('mcp_saved_file_save')[0]).toMatchObject({
			id: SERVER,
			staged: STAGED,
			workdir: '/proj',
			relPath: '/proj/out/frames.json'
		});
		expect(calls('mcp_saved_file_discard')[0]).toEqual({ id: SERVER, staged: STAGED });
		// The model sees the name it asked for, never the staged one.
		expect(out.result).not.toContain('.haruspex-saves');
		expect(out.result).toContain('[Result](out/frames.json)');
		expect(out.result).toContain('Saved as /proj/out/frames.json in the working folder.');
	});

	it('goes out as it is when the server has no folder here', async () => {
		registerMcpTools(SERVER, 'Browser', [evaluate], ['browser_evaluate']);
		serve(null);
		await executeTool(
			'mcp__srv-1__browser_evaluate',
			{ function: '() => 1', filename: 'frames.json' },
			ctx({ codeSessionId: 'code-1', workingDir: '/proj' })
		);
		expect(calls('mcp_call_tool')[0].arguments).toEqual({
			function: '() => 1',
			filename: 'frames.json'
		});
		expect(calls('mcp_saved_file_save')).toHaveLength(0);
	});

	it('leaves a call without a name alone', async () => {
		registerMcpTools(SERVER, 'Browser', [evaluate], ['browser_evaluate']);
		serve();
		await executeTool('mcp__srv-1__browser_evaluate', { function: '() => 1' }, ctx());
		expect(calls('mcp_saved_file_stage')).toHaveLength(0);
	});
});

describe('a file Playwright names itself', () => {
	const click = tool('browser_click');
	const LINKED = '### Result\n- New console entries: .playwright-mcp/console-1.log#L1-L2';

	it('is copied into the working folder and linked there', async () => {
		registerMcpTools(SERVER, 'Browser', [click], ['browser_click']);
		vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => {
			if (cmd === 'mcp_call_tool') return complete(LINKED);
			if (cmd === 'mcp_outputs_bring') {
				const { text } = args as { text: string };
				return text.replace('.playwright-mcp/', '.haruspex/playwright/');
			}
			return undefined;
		});
		const out = await executeTool(
			'mcp__srv-1__browser_click',
			{},
			ctx({ codeSessionId: 'code-1', workingDir: '/proj' })
		);
		const bring = vi.mocked(invoke).mock.calls.find(([c]) => c === 'mcp_outputs_bring');
		expect(bring?.[1]).toEqual({ id: SERVER, text: LINKED, workdir: '/proj' });
		expect(out.result).toContain('.haruspex/playwright/console-1.log#L1-L2');
	});

	it('stays where it is in a read-only session, and nothing is asked of Rust', async () => {
		registerMcpTools(SERVER, 'Browser', [click], ['browser_click']);
		vi.mocked(invoke).mockResolvedValue(complete(LINKED));
		const out = await executeTool(
			'mcp__srv-1__browser_click',
			{},
			ctx({ codeSessionId: 'code-1', workingDir: '/proj', codeReadOnly: true })
		);
		expect(vi.mocked(invoke).mock.calls.some(([c]) => c === 'mcp_outputs_bring')).toBe(false);
		expect(out.result).toContain('.playwright-mcp/console-1.log');
	});
});
