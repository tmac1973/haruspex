import { afterEach, describe, expect, it, vi } from 'vitest';
import { SECRET_WAIT_PREFIX, TerminalCommandWatch } from './terminalCommand';
import {
	isPtyBusy,
	ptyBusyCommand,
	secretWaitPrompt,
	setPtyBusy,
	setSecretWait
} from '#lib/stores/shellPtyBusy.svelte.ts';
import type { CoreToolStepUpdate } from '#lib/stores/chat/coreTurnAwait.ts';

const notify = vi.hoisted(() => vi.fn(async () => {}));
vi.mock('#lib/notify.ts', () => ({ notify }));

const step = (status: string, extra: Partial<CoreToolStepUpdate> = {}): CoreToolStepUpdate => ({
	stepId: 'call_1',
	toolName: 'run_command',
	status,
	label: 'run_command: make test',
	detail: null,
	...extra
});

afterEach(() => {
	setPtyBusy(7, null);
	setSecretWait(7, null);
	notify.mockClear();
});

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

	it('asks for the password while the command waits at its prompt', () => {
		const watch = new TerminalCommandWatch(7);
		watch.onStep(step('progress', { detail: 'sudo dnf upgrade' }));
		watch.onStep(step('progress', { detail: `${SECRET_WAIT_PREFIX}[sudo] password for tim:` }));
		expect(secretWaitPrompt(7)).toBe('[sudo] password for tim:');
		// The command still holds the terminal, and the badge names it.
		expect(ptyBusyCommand(7)).toBe('sudo dnf upgrade');
		watch.onStep(step('progress', { detail: 'sudo dnf upgrade' }));
		expect(secretWaitPrompt(7)).toBeNull();
		watch.onStep(step('progress', { detail: `${SECRET_WAIT_PREFIX}[sudo] password for tim:` }));
		watch.onStep(step('done'));
		expect(secretWaitPrompt(7)).toBeNull();
		expect(isPtyBusy(7)).toBe(false);
	});

	it('notifies once a turn when Haruspex is not in front', () => {
		const focus = vi.spyOn(document, 'hasFocus').mockReturnValue(false);
		const watch = new TerminalCommandWatch(7);
		const waiting = step('progress', { detail: `${SECRET_WAIT_PREFIX}Password:` });
		watch.onStep(waiting);
		watch.onStep(step('progress', { detail: 'su' }));
		watch.onStep(waiting);
		expect(notify).toHaveBeenCalledTimes(1);
		expect(notify).toHaveBeenCalledWith('Haruspex is waiting for your password', 'Password:');
		focus.mockRestore();
	});
});
