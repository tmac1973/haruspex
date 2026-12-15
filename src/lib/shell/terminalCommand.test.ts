import { afterEach, describe, expect, it } from 'vitest';
import { TerminalCommandWatch } from './terminalCommand';
import { isPtyBusy, ptyBusyCommand, setPtyBusy } from '#lib/stores/shellPtyBusy.svelte.ts';
import type { CoreToolStepUpdate } from '#lib/stores/chat/coreTurnAwait.ts';

const step = (status: string, extra: Partial<CoreToolStepUpdate> = {}): CoreToolStepUpdate => ({
	stepId: 'call_1',
	toolName: 'run_command',
	status,
	label: 'run_command: make test',
	detail: null,
	...extra
});

afterEach(() => setPtyBusy(7, null));

describe('TerminalCommandWatch', () => {
	it('holds the terminal busy from the progress line until the step ends', () => {
		const watch = new TerminalCommandWatch(7);
		watch.onStep(step('running'));
		// Running alone may still be waiting on an approval: nothing is in the terminal.
		expect(isPtyBusy(7)).toBe(false);
		watch.onStep(step('progress', { detail: 'make test' }));
		expect(ptyBusyCommand(7)).toBe('make test');
		watch.onStep(step('done'));
		expect(isPtyBusy(7)).toBe(false);
	});

	it('frees the terminal when the turn ends mid-command', () => {
		const watch = new TerminalCommandWatch(7);
		watch.onStep(step('progress', { detail: 'make test' }));
		watch.end();
		expect(isPtyBusy(7)).toBe(false);
	});

	it('ignores other tools and a tab with no terminal', () => {
		const watch = new TerminalCommandWatch(7);
		watch.onStep(step('progress', { toolName: 'generate_image', detail: 'Drawing… 2 s' }));
		expect(isPtyBusy(7)).toBe(false);
		new TerminalCommandWatch(null).onStep(step('progress', { detail: 'ls' }));
		expect(isPtyBusy(7)).toBe(false);
	});

	it('leaves the terminal alone when another step ends', () => {
		const watch = new TerminalCommandWatch(7);
		watch.onStep(step('progress', { detail: 'make test' }));
		watch.onStep(step('done', { stepId: 'call_2' }));
		expect(isPtyBusy(7)).toBe(true);
	});
});
