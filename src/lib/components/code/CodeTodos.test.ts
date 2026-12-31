import { describe, expect, it } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import type { CodeSessionView } from '#lib/code/sessionView.ts';
import { TODO_TOOL } from '#lib/code/todos.ts';
import CodeTodos from './CodeTodos.svelte';

const session = (todos: unknown) =>
	({
		messages: [{ role: 'user', content: 'go' }],
		messageSteps: {},
		searchSteps: [{ id: 's', toolName: TODO_TOOL, query: '', status: 'done', args: { todos } }],
		busy: true
	}) as unknown as CodeSessionView;

const LIST = [
	{ content: 'Read the code', status: 'completed' },
	{ content: 'Write the fix', status: 'in_progress' },
	{ content: 'Run the tests', status: 'pending' }
];

describe('the to-do list', () => {
	it('shows each step with its state', () => {
		render(CodeTodos, { props: { session: session(LIST) } });
		screen.getByText('To-do 1/3');
		const rows = screen.getAllByRole('listitem').map((li) => li.textContent?.trim());
		expect(rows).toEqual(['✓ Read the code', '▸ Write the fix', '· Run the tests']);
		screen.getByRole('img', { name: 'Running' });
	});

	it('folds to one line with the step in progress, and stays so', async () => {
		const first = render(CodeTodos, { props: { session: session(LIST) } });
		await fireEvent.click(screen.getByRole('button'));
		expect(screen.queryAllByRole('listitem')).toHaveLength(0);
		screen.getByText('Write the fix');
		first.unmount();
		render(CodeTodos, { props: { session: session(LIST) } });
		expect(screen.queryAllByRole('listitem')).toHaveLength(0);
		await fireEvent.click(screen.getByRole('button'));
		expect(screen.getAllByRole('listitem')).toHaveLength(3);
	});

	it('is not there without a list', () => {
		render(CodeTodos, { props: { session: session([]) } });
		expect(screen.queryByTestId('code-todos')).toBeNull();
	});
});
