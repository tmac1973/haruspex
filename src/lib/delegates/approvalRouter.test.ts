import { afterEach, describe, expect, it, vi } from 'vitest';
import { registerSessionCheckpointHandler } from '#lib/agent/checkpointGate.ts';
import {
	commandReasons,
	routeCoreApproval,
	routeCoreFileConflict,
	routeCoreCheckpoint,
	routeCoreReviewEditor
} from '#lib/delegates/approvalRouter.ts';
import { getPendingEdit } from '#lib/stores/fileEditor.svelte.ts';
import { getPendingConflict, resolveConflict } from '#lib/stores/fileConflict.svelte.ts';
import {
	forgetAllApprovals,
	getPendingMcpApproval,
	isAlwaysAllowed,
	resolveMcpApproval
} from '#lib/stores/mcpApproval.svelte.ts';
import { getPendingSkillApproval, resolveSkillApproval } from '#lib/stores/skillApproval.svelte.ts';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { beginHostedTurn, type HostedTurnContext } from '#lib/delegates/hostedTools.ts';
import {
	codeApprovalKey,
	getPendingCommandApproval,
	resetSessionApproval,
	resolveCommandApproval,
	SHELL_APPROVAL_KEY,
	type CommandApprovalChoice
} from '#lib/stores/codeCommandApproval.svelte.ts';
import {
	approveChatSandbox,
	forgetChatSandboxApproval,
	getPendingApproval,
	resolveApproval,
	type SandboxApprovalChoice
} from '#lib/stores/sandboxApproval.svelte.ts';

const project = vi.hoisted(() => ({
	noteProjectSkill: vi.fn(),
	trustApprovedAgentsMd: vi.fn(async () => {})
}));
vi.mock('#lib/skills/project.ts', () => project);

describe('commandReasons', () => {
	it("lists core's reasons, naming a reach into the app apart from a risky command", () => {
		const request = {
			detail: 'rm -rf ~/.local/share/com.haruspex.app',
			payload: {
				command: 'rm -rf ~/.local/share/com.haruspex.app',
				reasons: ["touches Haruspex's data directory", 'looks destructive or hard to undo']
			}
		};
		expect(commandReasons(request)).toEqual([
			{ label: 'outside the project', description: "touches Haruspex's data directory" },
			{ label: 'risky command', description: 'looks destructive or hard to undo' }
		]);
	});

	it("says why core asks about a push, in core's words", () => {
		const why = "changes pb_migrations or pb_hooks, which reaches the live site's data";
		expect(commandReasons({ payload: { reasons: [why] } })).toEqual([
			{ label: why, description: why }
		]);
	});

	it('gives none for a request without them', () => {
		expect(commandReasons({ detail: 'ls' })).toEqual([]);
		expect(commandReasons({ payload: { reasons: 'nope' } })).toEqual([]);
		expect(commandReasons({ payload: { reasons: [3, ''] } })).toEqual([]);
	});
});

describe('routeCoreApproval, for Python', () => {
	const python = (mode = 'once-per-chat') => ({
		kind: 'sandbox',
		session_id: 'chat-1',
		detail: 'print(1)',
		payload: { code: 'print(1)', mode }
	});

	async function answer(choice: SandboxApprovalChoice, request = python()) {
		const reply = routeCoreApproval(request);
		await vi.waitFor(() => expect(getPendingApproval()).not.toBeNull());
		resolveApproval(choice);
		return reply;
	}

	it('tells core which button was pressed', async () => {
		expect(await answer('allow_once')).toBe('approved');
		expect(await answer('allow_chat')).toBe('approvedForChat');
		expect(await answer('allow_once', python('every-run'))).toBe('approved');
		expect(await answer('deny')).toEqual({ denied: { reason: 'User denied Python run' } });
	});

	it('asks whenever core does, even in a chat whose Python was restored', async () => {
		// Reopening a chat runs its earlier Python again, and marks it allowed here.
		approveChatSandbox('chat-1');
		expect(await answer('allow_once')).toBe('approved');
		forgetChatSandboxApproval('chat-1');
	});
});

describe('routeCoreApproval, for a command', () => {
	const risky = (sessionId: string, kind = 'command') => ({
		kind,
		session_id: sessionId,
		title: 'Run shell command',
		detail: 'rm -rf build',
		payload: { command: 'rm -rf build', reasons: ['looks destructive or hard to undo'] }
	});
	const intoTheApp = (sessionId: string) => ({
		...risky(sessionId),
		detail: 'cat ~/.local/share/com.haruspex.app/haruspex.db',
		payload: { reasons: ["touches Haruspex's data directory"] }
	});

	/** Start an approval and answer its dialog, once it is up. */
	async function answer(request: Record<string, unknown>, choice: CommandApprovalChoice) {
		const reply = routeCoreApproval(request);
		await vi.waitFor(() => expect(getPendingCommandApproval()).not.toBeNull());
		resolveCommandApproval(choice);
		return reply;
	}

	afterEach(() => {
		for (const key of [codeApprovalKey('s1'), codeApprovalKey('s2'), SHELL_APPROVAL_KEY]) {
			resetSessionApproval(key);
		}
	});

	it('asks each time until the user allows the session', async () => {
		expect(await answer(risky('s1'), 'allow_once')).toBe('approved');
		expect(await answer(risky('s1'), 'allow_session')).toBe('approved');
		// Not asked again: no dialog is waiting, and the answer is already in.
		expect(await routeCoreApproval(risky('s1'))).toBe('approved');
		expect(getPendingCommandApproval()).toBeNull();
	});

	it("keeps one session's answer to that session, and the Shell tab's to the Shell tab", async () => {
		await answer(risky('s1'), 'allow_session');
		expect(await answer(risky('s2'), 'deny')).toEqual({ denied: { reason: 'User denied' } });
		// A terminal command is asked about on its own.
		expect(await answer(risky('s1', 'shell_command'), 'allow_once')).toBe('approved');
	});

	it('asks about every command of a read-only session, whatever was allowed', async () => {
		await answer(risky('s1'), 'allow_session');
		const reading = {
			...risky('s1'),
			detail: 'ls',
			payload: {
				reasons: ['this session only reads, so every command it runs is checked with you'],
				alwaysAsk: true
			}
		};
		expect(await answer(reading, 'allow_session')).toBe('approved');
		expect(await answer(reading, 'deny')).toEqual({ denied: { reason: 'User denied' } });
	});

	it('leaves "Allow for this session" off a prompt it would not remember', async () => {
		const reply = routeCoreApproval(intoTheApp('s1'));
		await vi.waitFor(() => expect(getPendingCommandApproval()).not.toBeNull());
		expect(getPendingCommandApproval()?.sessionAllowed).toBe(false);
		resolveCommandApproval('allow_once');
		await reply;

		const asked = routeCoreApproval(risky('s1'));
		await vi.waitFor(() => expect(getPendingCommandApproval()).not.toBeNull());
		expect(getPendingCommandApproval()?.sessionAllowed).toBe(true);
		resolveCommandApproval('deny');
		await asked;
	});

	it('tells the turn this window started that it waits on the user, then that it no longer does', async () => {
		const waits: boolean[] = [];
		const end = beginHostedTurn('s2', {
			onApprovalWait: (waiting: boolean) => void waits.push(waiting)
		} as HostedTurnContext);
		try {
			const reply = routeCoreApproval(risky('s2'));
			await vi.waitFor(() => expect(getPendingCommandApproval()).not.toBeNull());
			expect(waits).toEqual([true]);
			resolveCommandApproval('allow_once');
			expect(await reply).toBe('approved');
			expect(waits).toEqual([true, false]);
		} finally {
			end();
		}
	});

	it('names the Code session that asks, when this window started its turn', async () => {
		const end = beginHostedTurn('s2', {
			requester: () => 'Fix the login bug'
		} as HostedTurnContext);
		try {
			const reply = routeCoreApproval(risky('s2'));
			await vi.waitFor(() => expect(getPendingCommandApproval()).not.toBeNull());
			expect(getPendingCommandApproval()?.requester).toBe('Fix the login bug');
			resolveCommandApproval('deny');
			await reply;
		} finally {
			end();
		}
		// A turn this window did not start is not given the title of the request.
		const other = routeCoreApproval(risky('s1'));
		await vi.waitFor(() => expect(getPendingCommandApproval()).not.toBeNull());
		expect(getPendingCommandApproval()?.requester).toBeNull();
		resolveCommandApproval('deny');
		await other;
	});

	it('asks about a command that reaches into the app every time', async () => {
		await answer(risky('s1'), 'allow_session');
		expect(await answer(intoTheApp('s1'), 'allow_session')).toBe('approved');
		// "For the session" did not stick for it.
		expect(await answer(intoTheApp('s1'), 'deny')).toEqual({ denied: { reason: 'User denied' } });
	});
});

it('asks about a tool with a rule every time, and never remembers it', async () => {
	const ask = async (alwaysAsk: boolean) => {
		const reply = routeCoreApproval({
			session_id: 'c1',
			kind: 'mcp',
			payload: {
				serverId: 'at',
				serverLabel: 'App Toolchest',
				toolName: 'app_promote',
				args: { ref: 'abc' },
				alwaysAsk,
				why: 'This publishes commit abc.'
			}
		});
		await vi.waitFor(() => expect(getPendingMcpApproval()).not.toBeNull());
		const shown = getPendingMcpApproval();
		resolveMcpApproval('allow_always');
		expect(await reply).toBe('approved');
		return shown;
	};
	try {
		expect(await ask(true)).toMatchObject({ alwaysAsk: true, why: 'This publishes commit abc.' });
		// The answer was not kept, so the plain one still asks; its answer is.
		await ask(false);
		expect(isAlwaysAllowed('at', 'app_promote')).toBe(true);
		expect(await ask(true)).toMatchObject({ alwaysAsk: true });
	} finally {
		forgetAllApprovals();
	}
});

it('names the session that asks for a tool or a skill', async () => {
	const tool = routeCoreApproval({
		session_id: 'c1',
		kind: 'mcp',
		payload: { server_id: 's', server_label: 'GitHub', tool_name: 'create_issue', args: {} }
	});
	await vi.waitFor(() => expect(getPendingMcpApproval()?.sessionId).toBe('c1'));
	resolveMcpApproval('deny');
	await tool;
	const skill = routeCoreReviewEditor({
		session_id: 'c1',
		kind: 'skill',
		payload: { name: 'release', text: 'v1', dir: '/s' }
	});
	await vi.waitFor(() => expect(getPendingSkillApproval()?.sessionId).toBe('c1'));
	resolveSkillApproval({ kind: 'rejected', reason: '' });
	await skill;
});

describe('routeCoreFileConflict', () => {
	it.each([
		['overwrite', 'overwrite'],
		['counter', 'keepBoth'],
		['cancel', 'keepExisting']
	] as const)('sends core %s as %s', async (choice, reply) => {
		const asked = routeCoreFileConflict({ session_id: 'chat-1', path: 'notes.md' });
		await vi.waitFor(() => expect(getPendingConflict()).not.toBeNull());
		expect(getPendingConflict()).toMatchObject({ path: 'notes.md', chatId: 'chat-1' });
		resolveConflict(choice);
		expect(await asked).toBe(reply);
	});
});

describe('routeCoreReviewEditor, for a skill or an AGENTS.md', () => {
	const review = (over: Record<string, unknown>) =>
		routeCoreReviewEditor({
			kind: 'skill',
			title: 'ship',
			payload: {
				kind: 'skill',
				name: 'ship',
				dir: '/r/.agents/skills/ship',
				project: true,
				root: '/r',
				text: 'as written',
				current: null,
				...over
			}
		});
	const pending = () =>
		vi.waitFor(() => {
			const asked = getPendingSkillApproval();
			expect(asked).not.toBeNull();
			return asked!;
		});
	const save = async (text: string) => {
		await (await pending()).save(text);
		resolveSkillApproval({ kind: 'saved', edited: true });
	};
	afterEach(() => vi.clearAllMocks());

	it("gives core the edited text, and counts a repo's new skill as seen", async () => {
		const asked = review({});
		await save('as edited');
		expect(await asked).toEqual({ accepted: true, payload: { text: 'as edited' } });
		expect(project.noteProjectSkill).toHaveBeenCalledWith('/r', 'ship');
		expect(project.trustApprovedAgentsMd).not.toHaveBeenCalled();
	});

	it('trusts the repo whose AGENTS.md was just approved', async () => {
		const asked = review({ kind: 'agentsMd', name: 'AGENTS.md', dir: '/r/AGENTS.md' });
		await save('# Build');
		expect((await asked).accepted).toBe(true);
		expect(project.trustApprovedAgentsMd).toHaveBeenCalledWith('/r');
	});

	it("leaves a repo's trust alone in a browser, which may not change it", async () => {
		__setTransportRuntimeForTest('browser');
		try {
			const skill = review({});
			await save('x');
			expect((await skill).accepted).toBe(true);
			const agentsMd = review({ kind: 'agentsMd', name: 'AGENTS.md', dir: '/r/AGENTS.md' });
			await save('# Build');
			expect((await agentsMd).accepted).toBe(true);
		} finally {
			__setTransportRuntimeForTest(null);
		}
		expect(project.noteProjectSkill).not.toHaveBeenCalled();
		expect(project.trustApprovedAgentsMd).not.toHaveBeenCalled();
	});

	it("touches no repo's trust for the user's own skill, or after a no", async () => {
		const own = review({ root: null, project: false });
		await save('x');
		expect((await own).accepted).toBe(true);
		const declined = review({});
		await pending();
		resolveSkillApproval({ kind: 'rejected', reason: 'too long' });
		expect(await declined).toEqual({ accepted: false, payload: { reason: 'too long' } });
		expect(project.noteProjectSkill).not.toHaveBeenCalled();
	});
});

describe('routeCoreReviewEditor, for files of the working folder', () => {
	it('opens them in the editor and answers when the user closes it', async () => {
		const asked = routeCoreReviewEditor({
			session_id: 'job-1-run-2',
			kind: 'workdir_files',
			payload: { workdir: '/work', files: ['plan/overview.md', 7], title: 'Project overview' }
		});
		await Promise.resolve();
		const open = getPendingEdit();
		expect(open?.workdir).toBe('/work');
		expect(open?.files).toEqual(['plan/overview.md']);
		expect(open?.title).toBe('Project overview');
		open?.finish({ saved: ['plan/overview.md'] });
		expect(await asked).toEqual({ accepted: true, payload: { saved: ['plan/overview.md'] } });
	});
});

describe('routeCoreCheckpoint', () => {
	const picture = 'data:image/png;base64,AAAA';
	let unregister = () => {};
	afterEach(() => unregister());

	async function answer(action: 'continue' | 'unlimited', text: string, images: string[]) {
		unregister = registerSessionCheckpointHandler('c1', async () => ({
			action,
			steering: { text, images }
		}));
		return routeCoreCheckpoint({ sessionId: 'c1', kind: 'step_limit', stepsTaken: 15 });
	}

	it("sends core the pictures of the user's answer with its words", async () => {
		expect(await answer('continue', 'like this', [picture])).toMatchObject({
			action: 'continue',
			steering: 'like this',
			images: [picture]
		});
		expect(await answer('unlimited', '', [picture])).toEqual({
			action: 'unlimited',
			steering: undefined,
			images: [picture]
		});
		expect(await answer('continue', 'go on', [])).not.toHaveProperty('images');
	});
});
