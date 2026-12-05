import { describe, it, expect, vi, beforeEach } from 'vitest';

const mocks = vi.hoisted(() => ({
	chatCompletion: vi.fn(),
	withInferenceSlot: vi.fn(),
	coreTurn: vi.fn()
}));

vi.mock('#lib/api.ts', () => ({ chatCompletion: mocks.chatCompletion }));
vi.mock('#lib/agent/inferenceQueue.svelte.ts', () => ({
	withInferenceSlot: mocks.withInferenceSlot
}));
// With no backend of its own, the session is titled by a core turn.
vi.mock('#lib/ipc/rpc.ts', () => ({ rpc: { core_ephemeral_turn: mocks.coreTurn } }));
vi.mock('#lib/inference/descriptor.ts', () => ({
	resolveBackendDescriptor: () => ({ kind: 'local' })
}));
vi.mock('#lib/stores/settings.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/stores/settings.ts')>()),
	getChatTemplateKwargs: (_d: unknown, thinking: boolean) => ({ enable_thinking: thinking }),
	getOpenRouterReasoningParam: () => null,
	getSamplingParams: () => ({ temperature: 0.7 })
}));
vi.mock('#lib/debugLog.ts', async (importOriginal) =>
	(await import('#lib/testing/debugLog.ts')).mockDebugLog(importOriginal)
);

import {
	cleanTitle,
	isSlashCommand,
	nameSession,
	skillNamingText,
	titleFromMessage
} from './sessionTitle';

beforeEach(() => {
	mocks.chatCompletion.mockReset().mockResolvedValue({ content: 'Fix the build' });
	mocks.coreTurn.mockReset().mockResolvedValue({ finalText: 'Fix the build' });
	mocks.withInferenceSlot
		.mockReset()
		.mockImplementation((_o: unknown, fn: () => Promise<unknown>) => fn());
});

describe('nameSession', () => {
	it('asks the session backend for a short title, queued, with reasoning off', async () => {
		const backend = { baseUrl: 'http://box:8080', modelId: 'qwen' };
		expect(await nameSession('the build fails on main', backend)).toBe('Fix the build');
		expect(mocks.withInferenceSlot).toHaveBeenCalledWith(
			{ consumer: 'code', backend },
			expect.any(Function)
		);
		const req = mocks.chatCompletion.mock.calls[0][0];
		expect(req.backend).toBe(backend);
		expect(req.tools).toBeUndefined();
		expect(req.max_tokens).toBeLessThanOrEqual(64);
		expect(req.chat_template_kwargs).toEqual({ enable_thinking: false });
		expect(req.messages.at(-1).content).toContain('the build fails on main');
	});

	it('asks core when the session has no backend of its own', async () => {
		expect(await nameSession('the build fails on main', null)).toBe('Fix the build');
		expect(mocks.chatCompletion).not.toHaveBeenCalled();
		const { req } = mocks.coreTurn.mock.calls[0][0];
		expect(req.userMessage).toContain('the build fails on main');
		expect(req.maxTokens).toBeLessThanOrEqual(64);
		expect(req.thinkingEnabled).toBe(false);
	});

	it('falls back to the message when the call fails', async () => {
		mocks.coreTurn.mockRejectedValueOnce(new Error('offline'));
		expect(await nameSession(`  fix   the\nbuild ${'x'.repeat(80)}`, null)).toBe(
			titleFromMessage(`fix the build ${'x'.repeat(80)}`)
		);
	});

	it('falls back to the message when the reply is empty', async () => {
		mocks.coreTurn.mockResolvedValueOnce({ finalText: '<think>hmm</think>  ' });
		expect(await nameSession('add a readme', null)).toBe('add a readme');
	});
});

describe('cleanTitle', () => {
	it('strips reasoning, quotes, labels and the trailing period', () => {
		expect(cleanTitle('<think>a title?</think>\n"Fix the README typo."')).toBe(
			'Fix the README typo'
		);
		expect(cleanTitle('Title: “Add dark mode”')).toBe('Add dark mode');
		expect(cleanTitle("'Port the user's script'\nmore")).toBe("Port the user's script");
		expect(cleanTitle('<think>never closed')).toBe('');
	});

	it('keeps at most 60 characters', () => {
		expect(cleanTitle('word '.repeat(30))).toHaveLength(59);
	});
});

describe('skillNamingText', () => {
	it('names the skill and what followed the command', () => {
		expect(skillNamingText('init', '/init')).toBe('Run the init skill');
		expect(skillNamingText('review', '  /review  the diff ')).toBe(
			'Run the review skill: the diff'
		);
	});
});

describe('isSlashCommand', () => {
	it('is a message that starts with a slash', () => {
		expect(isSlashCommand(' /init')).toBe(true);
		expect(isSlashCommand('fix /etc/hosts')).toBe(false);
	});
});
