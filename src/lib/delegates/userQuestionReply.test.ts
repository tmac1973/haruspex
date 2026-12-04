import { describe, expect, it } from 'vitest';
import { coreAnswerText, coreQuestionRequest } from './userQuestionReply.ts';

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
