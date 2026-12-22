import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { NotebookCard, NotebookSource } from '#lib/notebooks/api.ts';
import type { ToolContext } from '#lib/agent/tools/types.ts';

const mocks = vi.hoisted(() => ({
	pythonUnavailable: vi.fn<() => string | null>(() => null),
	runPythonCard: vi.fn(),
	withOutput: vi.fn((_card: unknown, out: unknown) => JSON.stringify({ out })),
	getNotebook: vi.fn(),
	updateCard: vi.fn(),
	askApproval: vi.fn(),
	approveChatSandbox: vi.fn(),
	isChatSandboxApproved: vi.fn(() => false),
	sandboxApproval: 'every-run' as 'every-run' | 'once-per-chat' | 'never'
}));

vi.mock('#lib/notebooks/pythonRun.ts', () => ({
	pythonUnavailable: mocks.pythonUnavailable,
	runPythonCard: mocks.runPythonCard,
	sandboxIdFor: (id: string) => `notebook:${id}`,
	withOutput: mocks.withOutput
}));

vi.mock('#lib/notebooks/api.ts', () => ({
	getNotebook: mocks.getNotebook,
	updateCard: mocks.updateCard
}));

vi.mock('#lib/stores/sandboxApproval.svelte.ts', () => ({
	askApproval: mocks.askApproval,
	approveChatSandbox: mocks.approveChatSandbox,
	isChatSandboxApproved: mocks.isChatSandboxApproved
}));

vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({ sandboxApproval: mocks.sandboxApproval })
	})
);

import { describeRun, runCardForAgent } from '#lib/agent/tools/_notebookPython.ts';

const CARD = {
	id: 'c1',
	notebook_id: 'n1',
	kind: 'python',
	title: 'Calc',
	body: '1 + 1',
	meta: '{}',
	position: 0,
	version: 2,
	source: '{"kind":"user"}',
	row_count: 0,
	rows: [],
	created_at: 0,
	updated_at: 0,
	deleted_at: null
} as NotebookCard;

const SOURCE: NotebookSource = { kind: 'chat', ref: 'chat-1', label: 'Chat' };

function makeCtx(over: Partial<ToolContext> = {}): ToolContext {
	return {
		signal: new AbortController().signal,
		...over
	} as ToolContext;
}

beforeEach(() => {
	vi.clearAllMocks();
	mocks.pythonUnavailable.mockReturnValue(null);
	mocks.sandboxApproval = 'every-run';
	mocks.isChatSandboxApproved.mockReturnValue(false);
	mocks.askApproval.mockResolvedValue('allow_once');
	mocks.getNotebook.mockResolvedValue({ notebook: { id: 'n1' }, cards: [CARD] });
	mocks.runPythonCard.mockResolvedValue({
		stdout: '2\n',
		stderr: '',
		result: '2',
		error: null,
		artifacts: [],
		notes: [],
		duration_ms: 12,
		ran_at: 0,
		read_versions: {}
	});
	mocks.updateCard.mockResolvedValue(CARD);
});

describe('describeRun', () => {
	it('formats standard output without DataFrame note when result_csv is absent', () => {
		const text = describeRun({
			stdout: 'hello',
			stderr: '',
			result: '',
			error: null,
			artifacts: [],
			notes: [],
			duration_ms: 5,
			ran_at: 0,
			read_versions: {}
		});
		expect(text).toContain('hello');
		expect(text).not.toContain('DataFrame');
	});

	it('appends the DataFrame hint when result_csv is present', () => {
		const text = describeRun({
			stdout: '',
			stderr: '',
			result: 'a,b',
			error: null,
			artifacts: [],
			notes: [],
			duration_ms: 5,
			ran_at: 0,
			read_versions: {},
			result_csv: 'a,b\n1,2\n'
		});
		expect(text).toContain('DataFrame');
	});
});

describe('runCardForAgent', () => {
	it('returns early without running when Python is unavailable', async () => {
		mocks.pythonUnavailable.mockReturnValue('Python is disabled');
		const out = await runCardForAgent(CARD, makeCtx(), SOURCE);
		expect(out).toBe('Saved, not run: Python is disabled');
		expect(mocks.askApproval).not.toHaveBeenCalled();
		expect(mocks.runPythonCard).not.toHaveBeenCalled();
	});

	it('returns a decline message when the user denies approval', async () => {
		mocks.askApproval.mockResolvedValue('deny');
		const out = await runCardForAgent(CARD, makeCtx(), SOURCE);
		expect(out).toBe('Saved, not run: the user declined to run it.');
		expect(mocks.runPythonCard).not.toHaveBeenCalled();
	});

	it('remembers chat approval on allow_chat and skips prompting once approved', async () => {
		mocks.sandboxApproval = 'once-per-chat';
		mocks.askApproval.mockResolvedValue('allow_chat');
		await runCardForAgent(CARD, makeCtx(), SOURCE);
		expect(mocks.approveChatSandbox).toHaveBeenCalledWith('notebook:n1');

		mocks.askApproval.mockClear();
		mocks.isChatSandboxApproved.mockReturnValue(true);
		await runCardForAgent(CARD, makeCtx(), SOURCE);
		expect(mocks.askApproval).not.toHaveBeenCalled();
	});

	it('skips interactive approval for job runs and persists card output', async () => {
		const out = await runCardForAgent(CARD, makeCtx({ jobRunId: 42 }), SOURCE);
		expect(mocks.askApproval).not.toHaveBeenCalled();
		expect(mocks.runPythonCard).toHaveBeenCalledWith(CARD, [CARD]);
		expect(mocks.updateCard).toHaveBeenCalledWith('c1', 2, { meta: expect.any(String) }, SOURCE);
		expect(out).toContain('2');
	});

	it('reports execution errors gracefully', async () => {
		mocks.sandboxApproval = 'never';
		mocks.runPythonCard.mockRejectedValue(new Error('worker crashed'));
		const out = await runCardForAgent(CARD, makeCtx(), SOURCE);
		expect(out).toBe('Saved, but running it failed: worker crashed');
	});
});
