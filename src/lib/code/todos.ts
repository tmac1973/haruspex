/**
 * A Code session's to-do list: what the agent last wrote with `todo_write`
 * (`tools/native/todo.rs`, whose `parse` this holds to the rules of). There is
 * no other copy: the list is read from the session's own steps and messages,
 * so it follows a rewind, a fork and another page's save.
 */
import type { ChatMessage } from '#lib/api.ts';
import type { SearchStep } from '#lib/agent/turnTypes.ts';
import type { ChecklistEntry } from '#lib/ipc/gen/ChecklistEntry.ts';

export const TODO_TOOL = 'todo_write';

const MAX_ITEMS = 50;

export interface Todo {
	content: string;
	status: 'pending' | 'in_progress' | 'completed';
}

/** A status as the schema has it, or as models that learned another tool's words write it. */
const STATUSES: Record<string, Todo['status']> = {
	pending: 'pending',
	todo: 'pending',
	in_progress: 'in_progress',
	running: 'in_progress',
	completed: 'completed',
	done: 'completed'
};

function parseItem(item: unknown): Todo | null {
	const fields = (typeof item === 'string' ? { content: item } : item) as {
		content?: unknown;
		status?: unknown;
	} | null;
	const content = typeof fields?.content === 'string' ? fields.content.trim() : '';
	if (!content) return null;
	const word = fields?.status ?? 'pending';
	if (typeof word !== 'string') return null;
	const status = STATUSES[word.trim().toLowerCase().replace(/[- ]/g, '_')];
	return status ? { content, status } : null;
}

/** The list a call's arguments give, or null for one core refused. */
export function parseTodos(args: Record<string, unknown> | undefined): Todo[] | null {
	let todos = args?.todos;
	if (typeof todos === 'string') {
		try {
			todos = JSON.parse(todos);
		} catch {
			return null;
		}
	}
	if (!Array.isArray(todos) || todos.length > MAX_ITEMS) return null;
	const items = todos.map(parseItem);
	return items.every((t) => t !== null) ? items : null;
}

const isOpen = (todos: Todo[]): boolean => todos.some((t) => t.status !== 'completed');

/** The newest list in `messages`, if it has work left. */
export function openTodos(messages: ChatMessage[]): Todo[] | null {
	for (const m of messages.toReversed()) {
		for (const c of (m.tool_calls ?? []).toReversed()) {
			if (c.function.name !== TODO_TOOL) continue;
			let args: Record<string, unknown>;
			try {
				args = JSON.parse(c.function.arguments) as Record<string, unknown>;
			} catch {
				continue;
			}
			const todos = parseTodos(args);
			if (todos) return isOpen(todos) ? todos : null;
		}
	}
	return null;
}

function newestIn(steps: SearchStep[] | undefined): Todo[] | null {
	for (const step of (steps ?? []).toReversed()) {
		const todos = step.toolName === TODO_TOOL ? parseTodos(step.args) : null;
		if (todos) return todos;
	}
	return null;
}

/**
 * The list to show above the message box, or null. While a turn runs: the one
 * it wrote, else what the turn before it left undone. After it: what it left
 * undone. A turn that wrote none hides an older list, which it may have made
 * out of date.
 */
export function shownTodos(session: {
	messages: ChatMessage[];
	messageSteps: Record<number, SearchStep[]>;
	searchSteps: SearchStep[];
	busy: boolean;
}): Todo[] | null {
	const { messages, messageSteps, searchSteps, busy } = session;
	const own = busy ? newestIn(searchSteps) : null;
	if (own) return own.length > 0 ? own : null;
	// A turn's steps are on its last message; a running one's opening follows it.
	const last = messages.length - 1;
	const before = newestIn(messageSteps[last] ?? (busy ? messageSteps[last - 1] : undefined));
	return before && isOpen(before) ? before : null;
}

const CHECK_STATUS = { pending: 'todo', in_progress: 'running', completed: 'done' } as const;

export function checklistOf(todos: Todo[]): ChecklistEntry[] {
	return todos.map((t) => ({ label: t.content, status: CHECK_STATUS[t.status] }));
}
