import { describe, expect, it } from 'vitest';
import { closeWarning } from './closeWarning';
import type { SearchStep } from '#lib/agent/turnTypes.ts';

const card = (id: string, status: string, background = true) =>
	({ subtask: { id, status, background } }) as unknown as SearchStep;

const view = (over: Partial<Parameters<typeof closeWarning>[0]> = {}) => ({
	background: [],
	searchSteps: [],
	messageSteps: {},
	stopSubtask: () => {},
	...over
});

describe('closeWarning', () => {
	it('says nothing when nothing runs', () => {
		expect(closeWarning(view())).toBeNull();
		expect(closeWarning(view({ messageSteps: { 1: [card('a', 'done')] } }))).toBeNull();
	});

	it('names background processes', () => {
		const v = view({ background: [{ running: true }] as never });
		expect(closeWarning(v)).toBe('Closing it stops its background processes.');
	});

	it('counts background subtasks, but not blocking ones', () => {
		const one = view({ messageSteps: { 2: [card('a', 'running'), card('b', 'running', false)] } });
		expect(closeWarning(one)).toBe('Closing it stops a background subtask.');
		const both = view({
			background: [{ running: true }] as never,
			searchSteps: [card('a', 'queued')],
			messageSteps: { 2: [card('b', 'approval')] }
		});
		expect(closeWarning(both)).toBe(
			'Closing it stops its background processes and 2 background subtasks.'
		);
	});

	it("leaves out another computer's subtasks, which closing here doesn't stop", () => {
		const v = view({ stopSubtask: undefined, searchSteps: [card('a', 'running')] });
		expect(closeWarning(v)).toBeNull();
	});
});
