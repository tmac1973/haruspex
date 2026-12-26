import { describe, expect, it } from 'vitest';
import { coreAnswerText, coreQuestionRequest } from './userQuestionReply.ts';
import { imageSrc } from '#lib/images/url.ts';
import { sessions } from '#lib/stores/code/registry.svelte.ts';
import type { CodeSession } from '#lib/stores/code/state.svelte.ts';

describe('coreQuestionRequest', () => {
	it('shows the question with each option core offered', () => {
		expect(
			coreQuestionRequest({ question: 'Which shape?', options: ['A CLI', 'A web app'] })
		).toEqual({
			question: 'Which shape?',
			options: [{ label: 'A CLI' }, { label: 'A web app' }]
		});
	});

	it('lets the user pick several only when core asked for that', () => {
		expect(coreQuestionRequest({ question: 'Which?', multi_select: true }).allowMultiple).toBe(
			true
		);
		expect(coreQuestionRequest({ question: 'Which?', multi_select: false })).toEqual({
			question: 'Which?',
			options: []
		});
	});

	it("shows an option's description and the suggested one, matched by label", () => {
		expect(
			coreQuestionRequest({
				question: 'Approve?',
				options: ['Approve', 'Stop'],
				option_details: [
					{ label: 'Approve', description: 'Use this style.', recommended: true },
					{ label: 'Gone', description: 'Not offered.' }
				]
			}).options
		).toEqual([
			{ label: 'Approve', description: 'Use this style.', recommended: true },
			{ label: 'Stop' }
		]);
	});

	it('shows the picture core kept in the image cache above the question', () => {
		const hash = 'a'.repeat(64);
		const req = coreQuestionRequest({
			question: 'Approve?',
			options: ['Approve'],
			image: { hash, mime: 'image/png', width: 1024, height: 1024 }
		});
		expect(req.imageUrl).toBe(imageSrc(hash));
		expect(req.imageUrl).toBeTruthy();
		expect(coreQuestionRequest({ question: 'Approve?', image: { hash: 7 } }).imageUrl).toBe(
			undefined
		);
	});

	it('names the MCP server that asks, and offers the way to turn it down', () => {
		const asked = { question: 'Which?', asked_by: 'Tracker', decline: "Don't answer" };
		expect(coreQuestionRequest(asked)).toEqual({
			question: 'Which?',
			options: [],
			askedBy: 'Tracker',
			decline: "Don't answer"
		});
	});

	it('shows the longer text core sends under the question', () => {
		const body = 'Open problems:\n\n- The legs float.';
		expect(coreQuestionRequest({ question: 'Keep this model?', body }).body).toBe(body);
		expect(coreQuestionRequest({ question: 'Keep?', body: '  ' })).toEqual({
			question: 'Keep?',
			options: []
		});
		expect(coreQuestionRequest({ question: 'Keep?', body: 7 }).body).toBe(undefined);
	});

	it('names the job run or the open Code session that asks, so a client elsewhere knows whose question it is', () => {
		expect(coreQuestionRequest({ question: 'Approve?', session_id: 'job-4-run-17' }).runId).toBe(
			17
		);
		sessions.push({ id: 'code-1' } as CodeSession);
		try {
			const req = coreQuestionRequest({ question: 'Fill in AGENTS.md?', session_id: 'code-1' });
			expect(req.sessionId).toBe('code-1');
			expect(req.runId).toBe(undefined);
		} finally {
			sessions.length = 0;
		}
	});

	it('names a chat, a shell or a notebook by its id in core, and nothing it cannot read', () => {
		const owner = (session_id: unknown) => {
			const { sessionId, runId, chatId } = coreQuestionRequest({ question: 'Which?', session_id });
			expect([sessionId, runId]).toEqual([undefined, undefined]);
			return chatId;
		};
		expect(['chat-uuid', '7', 'notebook-n1'].map(owner)).toEqual(['chat-uuid', '7', 'notebook-n1']);
		expect(['', 7].map(owner)).toEqual([undefined, undefined]);
	});

	it('drops what is not a question or an option', () => {
		expect(coreQuestionRequest({ question: 7, options: ['Yes', 3, null] })).toEqual({
			question: '',
			options: [{ label: 'Yes' }]
		});
	});
});

describe('coreAnswerText', () => {
	it('sends a picked option back exactly as it was offered', () => {
		expect(coreAnswerText({ kind: 'selected', labels: ['Approve'] })).toBe('Approve');
	});

	it('sends typed text back as typed', () => {
		expect(coreAnswerText({ kind: 'freeText', text: 'Drop the UI phase' })).toBe(
			'Drop the UI phase'
		);
	});

	it('joins several picks, and keeps a note added to them', () => {
		expect(coreAnswerText({ kind: 'selected', labels: ['Red', 'Blue'] })).toBe('Red, Blue');
		expect(coreAnswerText({ kind: 'selected', labels: ['Red'], note: ' but darker ' })).toBe(
			'Red\n\nbut darker'
		);
		expect(coreAnswerText({ kind: 'selected', labels: [], note: 'neither' })).toBe('neither');
	});
});
