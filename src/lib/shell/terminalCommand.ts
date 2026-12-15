/**
 * The agent's command in a Shell tab's terminal, followed by its
 * `run_command` step. Core puts the command on the step as a progress line
 * once it is in the terminal; from then until the step ends the terminal is
 * busy, so the user can type into the command (a password, a [y/N]) while
 * the turn holds the prompt.
 *
 * When the command stops at a password prompt, the line says so instead
 * (`SECRET_WAIT_PREFIX`, as `shell/secret_prompt.rs` writes it): the terminal
 * asks the user to type it there, and takes the keyboard.
 */
import { notify } from '#lib/notify.ts';
import { CORE_STEP_PROGRESS } from '#lib/stores/chat/coreDriver.ts';
import type { CoreToolStepUpdate } from '#lib/stores/chat/coreTurnAwait.ts';
import { setPtyBusy, setSecretWait } from '#lib/stores/shellPtyBusy.svelte.ts';

/** How a step's progress line says its command waits at a password prompt. */
export const SECRET_WAIT_PREFIX = 'Waiting for your password: ';

export class TerminalCommandWatch {
	private stepId: string | null = null;
	private notified = false;

	/** `pty` is the tab's terminal; null when it has none. */
	constructor(private readonly pty: number | null) {}

	onStep(step: CoreToolStepUpdate): void {
		if (this.pty === null || step.toolName !== 'run_command') return;
		if (step.status === CORE_STEP_PROGRESS) {
			this.onProgress(this.pty, step.stepId, step.detail ?? '');
		} else if (step.stepId === this.stepId && step.status !== 'running') {
			this.end();
		}
	}

	private onProgress(pty: number, stepId: string, line: string): void {
		if (line.startsWith(SECRET_WAIT_PREFIX)) {
			const prompt = line.slice(SECRET_WAIT_PREFIX.length);
			if (this.stepId !== stepId) setPtyBusy(pty, '');
			this.stepId = stepId;
			setSecretWait(pty, prompt);
			this.tellIfAway(prompt);
			return;
		}
		this.stepId = stepId;
		setSecretWait(pty, null);
		setPtyBusy(pty, line);
	}

	/** Once a turn, when Haruspex isn't in front. */
	private tellIfAway(prompt: string): void {
		if (this.notified || typeof document === 'undefined' || document.hasFocus()) return;
		this.notified = true;
		void notify('Haruspex is waiting for your password', prompt);
	}

	/** The step ended, or the turn did. */
	end(): void {
		if (this.pty === null || this.stepId === null) return;
		this.stepId = null;
		setSecretWait(this.pty, null);
		setPtyBusy(this.pty, null);
	}
}
