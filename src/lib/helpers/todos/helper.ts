/**
 * The To-do list helper: `todo_write`, which core runs
 * (`tools/native/todo.rs`). Core also writes its line in the system prompt,
 * so a session with no window has it too.
 */
import { registerHelper } from '#lib/helpers/registry.ts';
import { TODO_TOOL } from '#lib/code/todos.ts';

registerHelper({
	id: 'todos',
	label: 'To-do list',
	summary: 'Shows the steps of longer work, and how far it is.',
	tooltip:
		'The agent writes its steps down and ticks them off as it goes. The list shows above the message box.',
	tools: [TODO_TOOL],
	writes: false,
	defaultOn: true,
	followsSettings: true
});
