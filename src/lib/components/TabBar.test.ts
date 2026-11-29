import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/svelte';

const m = vi.hoisted(() => ({
	chat: false,
	code: false,
	shell: false,
	notebooks: false,
	home: false,
	runs: [] as { status: string }[],
	queued: 0
}));

vi.mock('#lib/stores/activeTab.svelte.ts', () => ({
	getActiveTab: () => 'chat',
	setActiveTab: vi.fn(),
	visibleTabs: () => ['home', 'chat', 'notebooks', 'jobs', 'shell', 'code']
}));
vi.mock('#lib/stores/chat.svelte.ts', () => ({ isAnyChatBusy: () => m.chat }));
vi.mock('#lib/stores/code.svelte.ts', () => ({
	getOpenSessions: () => (m.code ? [{ status: 'running' }] : [])
}));
vi.mock('#lib/stores/shell.svelte.ts', () => ({ anyShellTurnRunning: () => m.shell }));
vi.mock('#lib/notebooks/notebookChat.svelte.ts', () => ({
	anyNotebookChatBusy: () => m.notebooks
}));
vi.mock('#lib/home/draftsInFlight.svelte.ts', () => ({ anyDraftInFlight: () => m.home }));
vi.mock('#lib/agent/jobs/runner.svelte.ts', () => ({
	getActiveRuns: () => m.runs,
	getQueueDepth: () => m.queued
}));
// A Svelte 5 component is a function; this one renders nothing.
vi.mock('#lib/components/tasks/TasksChip.svelte', () => ({ default: () => {} }));

import TabBar from './TabBar.svelte';

function dotted(): string[] {
	return screen
		.getAllByRole('tab')
		.filter((t) => t.querySelector('.badge'))
		.map((t) => t.textContent?.replace('●', '').trim() ?? '');
}

beforeEach(() => {
	Object.assign(m, {
		chat: false,
		code: false,
		shell: false,
		notebooks: false,
		home: false,
		runs: [],
		queued: 0
	});
});

describe('TabBar', () => {
	it('shows no dots when nothing runs', () => {
		render(TabBar);
		expect(dotted()).toEqual([]);
	});

	it('dots every tab whose work is running', () => {
		Object.assign(m, { chat: true, code: true, shell: true, notebooks: true, home: true });
		render(TabBar);
		expect(dotted()).toEqual(['Home', 'Chat', 'Notebooks', 'Shell', 'Code']);
	});

	it('keeps the Jobs badge on while a run waits for you', () => {
		Object.assign(m, { runs: [{ status: 'needs_input' }], queued: 0 });
		render(TabBar);
		expect(screen.getByTitle('Jobs running or queued').textContent).toBe('●');
	});

	it('counts running, waiting and queued runs together', () => {
		Object.assign(m, { runs: [{ status: 'running' }, { status: 'needs_input' }], queued: 1 });
		render(TabBar);
		expect(screen.getByTitle('Jobs running or queued').textContent).toBe('3');
	});
});
