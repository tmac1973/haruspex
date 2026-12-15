/**
 * The agent's command in a Shell tab's terminal, followed by its
 * `run_command` step. Core puts the command on the step as a progress line
 * once it is in the terminal; from then until the step ends the terminal is
 * busy, so the user can type into the command (a password, a [y/N]) while
 * the turn holds the prompt.
 */
import { CORE_STEP_PROGRESS } from '#lib/stores/chat/coreDriver.ts';
import type { CoreToolStepUpdate } from '#lib/stores/chat/coreTurnAwait.ts';
import { setPtyBusy } from '#lib/stores/shellPtyBusy.svelte.ts';

export class TerminalCommandWatch {
	private stepId: string | null = null;

	/** `pty` is the tab's terminal; null when it has none. */
	constructor(private readonly pty: number | null) {}

	onStep(step: CoreToolStepUpdate): void {
		if (this.pty === null || step.toolName !== 'run_command') return;
		if (step.status === CORE_STEP_PROGRESS) {
			this.stepId = step.stepId;
			setPtyBusy(this.pty, step.detail ?? '');
		} else if (step.stepId === this.stepId && step.status !== 'running') {
			this.end();
		}
	}

	/** The step ended, or the turn did. */
	end(): void {
		if (this.pty === null || this.stepId === null) return;
		this.stepId = null;
		setPtyBusy(this.pty, null);
	}
}
