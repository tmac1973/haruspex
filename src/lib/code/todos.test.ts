import { describe, expect, it } from 'vitest';
import type { ChatMessage } from '#lib/api.ts';
import type { SearchStep } from '#lib/agent/turnTypes.ts';
import { openTodos, parseTodos, shownTodos, TODO_TOOL, type Todo } from '#lib/code/todos.ts';

const todo = (content: string, status: Todo['status'] = 'pending'): Todo => ({ content, status });

const call = (todos: unknown): ChatMessage => ({
	role: 'assistant',
	content: '',
	tool_calls: [
		{
			id: 'c',
			type: 'function',
			function: { name: TODO_TOOL, arguments: JSON.stringify({ todos }) }
		}
	]
});
const step = (todos: unknown, toolName = TODO_TOOL): SearchStep => ({
	id: 's',
	toolName,
	query: '',
	status: 'done',
	args: { todos }
});
const user: ChatMessage = { role: 'user', content: 'go' };
const answer: ChatMessage = { role: 'assistant', content: 'done' };

describe('parseTodos', () => {
	// Core's `parse` is held to the same table (`tools/native/todo.rs`).
	it.each<[unknown, Todo[] | null]>([
		[[], []],
		[
			[
				{ content: ' Read ', status: 'completed' },
				{ content: 'Write', status: 'in_progress' }
			],
			[todo('Read', 'completed'), todo('Write', 'in_progress')]
		],
		[
			[
				{ content: 'a', status: 'Done' },
				{ content: 'b', status: 'in-progress' },
				{ content: 'c' },
				'd'
			],
			[todo('a', 'completed'), todo('b', 'in_progress'), todo('c'), todo('d')]
		],
		['[{"content":"a","status":"pending"}]', [todo('a')]],
		['a, b', null],
		[null, null],
		[{ content: 'a' }, null],
		[[{ status: 'pending' }], null],
		[[{ content: '  ', status: 'pending' }], null],
		[[{ content: 'a', status: 'cancelled' }], null],
		[[{ content: 'a', status: 1 }], null]
	])('reads %j', (todos, want) => {
		expect(parseTodos({ todos })).toEqual(want);
	});

	it('takes fifty items and no more', () => {
		expect(parseTodos({ todos: Array(50).fill('step') })).toHaveLength(50);
		expect(parseTodos({ todos: Array(51).fill('step') })).toBeNull();
		expect(parseTodos(undefined)).toBeNull();
	});
});

describe('openTodos', () => {
	it('is the newest list core took, while it has work left', () => {
		expect(openTodos([user, call(['a']), call(['b']), answer])).toEqual([todo('b')]);
		expect(openTodos([user, call(['a']), call('nonsense')])).toEqual([todo('a')]);
		expect(openTodos([user, call(['a']), call([todo('a', 'completed')])])).toBeNull();
		expect(openTodos([user, answer])).toBeNull();
	});
});

describe('shownTodos', () => {
	const session = (over: Partial<Parameters<typeof shownTodos>[0]>) => ({
		messages: [user, call(['old']), answer],
		messageSteps: {} as Record<number, SearchStep[]>,
		searchSteps: [] as SearchStep[],
		busy: false,
		...over
	});

	it('follows the running turn, even once everything is done', () => {
		const running = (steps: SearchStep[]) =>
			shownTodos(session({ busy: true, searchSteps: steps }));
		expect(running([step(['a']), step(['b']), step([], 'run_command')])).toEqual([todo('b')]);
		expect(running([step([todo('a', 'completed')])])).toEqual([todo('a', 'completed')]);
		expect(running([step(['a']), step([])])).toBeNull();
		expect(running([])).toBeNull();
	});

	it('keeps what the last turn left undone, into the next one', () => {
		const messageSteps = { 2: [step(['a'])] };
		expect(shownTodos(session({ messageSteps }))).toEqual([todo('a')]);
		const next = { messages: [user, call(['a']), answer, user], messageSteps, busy: true };
		expect(shownTodos(session(next))).toEqual([todo('a')]);
	});

	it('is gone once the work is done, or a later turn wrote no list', () => {
		const finished = { 2: [step([todo('a', 'completed')])] };
		expect(shownTodos(session({ messageSteps: finished }))).toBeNull();
		const later = {
			messages: [user, call(['a']), answer, user, answer],
			messageSteps: { 2: [step(['a'])] }
		};
		expect(shownTodos(session(later))).toBeNull();
	});

	it('goes back with a rewind', () => {
		const messageSteps = { 2: [step(['a'])], 5: [step([todo('a', 'completed')])] };
		const messages = [user, call(['a']), answer, user, call([]), answer];
		expect(shownTodos(session({ messages, messageSteps }))).toBeNull();
		expect(shownTodos(session({ messages: messages.slice(0, 3), messageSteps }))).toEqual([
			todo('a')
		]);
	});
});
