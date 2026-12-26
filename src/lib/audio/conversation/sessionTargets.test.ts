import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { CheckpointDecision } from '#lib/agent/turnTypes.ts';

const m = vi.hoisted(() => ({
	code: [] as Record<string, unknown>[],
	shells: [] as Record<string, unknown>[],
	chats: {} as Record<string, Record<string, unknown>>,
	notebooks: [] as { id: string; title: string }[],
	listed: true,
	shown: undefined as string | undefined,
	views: [] as { id: string; peer?: object }[],
	chatPeer: undefined as object | undefined,
	notebookPeer: null as object | null,
	did: [] as string[]
}));

vi.mock('#lib/stores/code.svelte.ts', () => ({
	getOpenSessions: () => m.code,
	setActiveSession: (id: string) => m.did.push(`session ${id}`),
	getActiveView: () => m.views[0] ?? null
}));
vi.mock('#lib/stores/shell.svelte.ts', () => ({
	SHELL_NOT_READY: 'not ready',
	getShellSessions: () => m.shells,
	setActiveShell: (id: string) => m.did.push(`shell ${id}`),
	getActiveShellSession: () => m.shells[0] ?? null
}));
vi.mock('#lib/notebooks/notebookChat.svelte.ts', () => ({
	getNotebookChat: (id: string) => m.chats[id],
	steerNotebookChat: vi.fn(async (id: string, text: string, opts: object) => {
		m.did.push(`${id}: ${text} ${JSON.stringify(opts)}`);
		return true;
	}),
	stopNotebookChat: (id: string) => m.did.push(`stop ${id}`),
	resolveNotebookCheckpoint: (id: string, { action }: CheckpointDecision) =>
		m.did.push(`${action} ${id}`)
}));
vi.mock('#lib/notebooks/chatPanel.svelte.ts', () => ({
	setNotebookChatOpen: (open: boolean) => m.did.push(`panel ${open}`),
	shownNotebookId: () => m.shown,
	getOpenPeerChat: () => m.notebookPeer
}));
vi.mock('#lib/stores/notebooks.svelte.ts', () => ({
	getNotebookList: () => m.notebooks,
	isNotebookListLoaded: () => m.listed,
	openNotebook: async (id: string) => void m.did.push(`notebook ${id}`)
}));
vi.mock('#lib/stores/activeTab.svelte.ts', () => ({
	setActiveTab: (tab: string) => m.did.push(`tab ${tab}`)
}));
vi.mock('#lib/stores/settingsNav.svelte.ts', () => ({
	closeSettings: () => m.did.push('settings closed')
}));
vi.mock('#lib/stores/activeChatSource.svelte.ts', () => ({
	getActiveChatSource: () => ({ peer: m.chatPeer })
}));
vi.mock('#lib/audio/conversation/chatTarget.ts', () => ({ openChatTarget: () => 'the chat' }));

import { codeTarget } from '#lib/audio/conversation/codeTarget.ts';
import { notebookTarget } from '#lib/audio/conversation/notebookTarget.ts';
import { shellTarget } from '#lib/audio/conversation/shellTarget.ts';
import { tabTarget } from '#lib/audio/conversation/tabTarget.ts';
import { ELSEWHERE, type ConversationTarget } from '#lib/audio/conversation/target.ts';

const now = (t: ConversationTarget) => [t.busy(), t.spoken(), t.aloud()];
const say = vi.fn<(text: string, interrupts?: boolean) => Promise<boolean>>();

beforeEach(() => {
	Object.assign(m, { code: [], shells: [], chats: {}, notebooks: [], views: [], did: [] });
	Object.assign(m, { listed: true, shown: undefined, chatPeer: undefined, notebookPeer: null });
	say.mockReset().mockImplementation(async (text) => text !== 'refused');
});

describe('a Code session', () => {
	const session = (over = {}) => ({
		id: 'c1',
		title: 'Fix the login',
		root: '/w/app',
		busy: false,
		spoken: false,
		aloud: false,
		folderMissing: false,
		say,
		stop: () => m.did.push('stop'),
		...over
	});

	it('is told what is said, and says what it does', async () => {
		m.code = [session({ busy: true, spoken: true }), session({ id: 'c2' })];
		const t = codeTarget('c1');
		expect([t.surface, t.key, t.sessionId(), t.label()]).toEqual([
			'code',
			'c1',
			'c1',
			'Fix the login'
		]);
		expect(now(t)).toEqual([true, true, false]);
		expect(await t.send('run the tests', true)).toBe(true);
		expect(await t.send('refused')).toBe(false);
		expect(say.mock.calls).toEqual([
			['run the tests', true],
			['refused', undefined]
		]);
		t.cancel();
		t.show();
		expect(m.did).toEqual(['stop', 'settings closed', 'tab code', 'session c1']);
	});

	it('takes nothing without its folder, and is gone when it is closed', async () => {
		m.code = [session({ title: '', folderMissing: true })];
		const t = codeTarget('c1');
		expect(t.label()).toBe('app · new session');
		expect(t.blocked()).toBe('Folder not found: /w/app');
		m.code = [session()];
		expect([t.blocked(), t.closed()]).toEqual([null, false]);
		m.code = [];
		expect(t.closed()).toBe(true);
		expect(await t.send('hello')).toBe(false);
		expect(now(t)).toEqual([false, false, false]);
	});
});

describe('a Shell tab', () => {
	const session = (over = {}) => ({
		id: 's1',
		name: 'Shell 1',
		coreSessionId: '7',
		boundSessionId: 7,
		isSubmitting: false,
		spoken: false,
		aloud: false,
		say,
		cancelTurn: () => m.did.push('stop'),
		setSidebarOpen: (open: boolean) => m.did.push(`sidebar ${open}`),
		...over
	});

	it('is told what is said, and goes by its terminal in core', async () => {
		m.shells = [session({ isSubmitting: true, spoken: true, aloud: true })];
		const t = shellTarget('s1');
		expect([t.surface, t.key, t.sessionId(), t.label()]).toEqual(['shell', 's1', '7', 'Shell 1']);
		expect(now(t)).toEqual([true, true, true]);
		expect(await t.send('what does this error mean', true)).toBe(true);
		expect(await t.send('refused')).toBe(false);
		expect(say.mock.calls).toEqual([
			['what does this error mean', true],
			['refused', undefined]
		]);
		t.cancel();
		t.show();
		expect(m.did).toEqual(['stop', 'settings closed', 'tab shell', 'shell s1', 'sidebar true']);
	});

	it('takes nothing before its terminal has started, and is gone when it is closed', async () => {
		m.shells = [session({ boundSessionId: null })];
		const t = shellTarget('s1');
		expect(t.blocked()).toBe('not ready');
		m.shells = [session()];
		expect([t.blocked(), t.closed()]).toEqual([null, false]);
		m.shells = [];
		expect(t.closed()).toBe(true);
		expect(await t.send('hello')).toBe(false);
	});
});

describe('a notebook’s chat', () => {
	it('is told what is said, also when another notebook is open', async () => {
		m.notebooks = [{ id: 'n1', title: 'Speakers' }];
		m.chats = { n1: { busy: true, spoken: true, aloud: false } };
		const t = notebookTarget('n1');
		expect([t.surface, t.key, t.sessionId(), t.label(), t.blocked()]).toEqual([
			'notebook',
			'n1',
			'notebook-n1',
			'Speakers',
			null
		]);
		expect(now(t)).toEqual([true, true, false]);
		expect(await t.send('add a card', true)).toBe(true);
		t.cancel();
		m.shown = 'n2';
		t.show();
		m.shown = 'n1';
		t.show();
		const shows = ['settings closed', 'tab notebooks', 'panel true'];
		expect(m.did).toEqual([
			'n1: add a card {"spoken":true,"interrupts":true}',
			'stop n1',
			...shows,
			'notebook n1',
			...shows
		]);
	});

	it('is gone when it is in Trash, but not before the list is read', () => {
		const t = notebookTarget('n1');
		expect(t.closed()).toBe(true);
		expect(t.label()).toBe('Notebook');
		m.listed = false;
		expect(t.closed()).toBe(false);
	});
});

it('answers a step limit where its turn waits', () => {
	const event = { kind: 'step_limit', stepsTaken: 9, stepBudget: 9, stepIncrement: 3 };
	const resolveCheckpoint = ({ action }: CheckpointDecision) => void m.did.push(action);
	m.code = [{ id: 'c1', pauseCheckpoint: event, resolveCheckpoint }];
	m.shells = [{ id: 's1', checkpoint: event, resolveCheckpoint }];
	m.chats = { n1: { checkpoint: event } };
	for (const t of [codeTarget('c1'), shellTarget('s1'), notebookTarget('n1')]) {
		expect(t.checkpoint()).toBe(event);
		t.resolveCheckpoint({ action: 'wrap_up' });
	}
	expect(m.did).toEqual(['wrap_up', 'wrap_up', 'wrap_up n1']);
	expect(codeTarget('gone').checkpoint()).toBeNull();
	expect(shellTarget('gone').checkpoint()).toBeNull();
});

describe('the tab on screen', () => {
	const opens = (tab: Parameters<typeof tabTarget>[0]) => {
		const found = tabTarget(tab);
		return typeof found === 'string' ? found : (found() as ConversationTarget).key;
	};

	it('gives what it shows', () => {
		m.views = [{ id: 'c1' }];
		m.shells = [{ id: 's1' }];
		m.shown = 'n1';
		expect([opens('code'), opens('shell'), opens('notebooks')]).toEqual(['c1', 's1', 'n1']);
		expect((tabTarget('chat') as () => unknown)()).toBe('the chat');
	});

	it('says why there is none', () => {
		expect(opens('code')).toBe('Open a Code session to talk to it');
		expect(opens('shell')).toBe('Open a shell to talk to its assistant');
		expect(opens('notebooks')).toBe('Open a notebook to talk to its agent');
		expect(opens('jobs')).toBe('No chat to talk to here');
	});

	it('has none with what runs on another computer', () => {
		m.chatPeer = m.notebookPeer = {};
		m.views = [{ id: 'c1', peer: { id: 'p', name: 'Desk' } }];
		m.shown = 'n1';
		expect([opens('chat'), opens('code'), opens('notebooks')]).toEqual([
			ELSEWHERE,
			ELSEWHERE,
			ELSEWHERE
		]);
	});
});
