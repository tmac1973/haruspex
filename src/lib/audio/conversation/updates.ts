/**
 * What a spoken conversation says of a turn that is at work, so that it is
 * never silent for long: a remark soon after a message, and then, after each
 * stretch of quiet, what the turn is doing.
 */
import { spokenStep } from '#lib/components/searchStepLabels.ts';
import type { CoreToolStepUpdate } from '#lib/stores/chat/coreTurnAwait.ts';

/** A message that has had no word of a reply for so long gets a remark. */
const REMARK_AFTER = 3_000;
/** The quiet before each update. The last one is for all that follow. */
const UPDATE_AFTER = [20_000, 45_000, 120_000];

const REMARKS = ['Let me think.', 'One moment.', 'Let me see.'];
const WHEN_WRITTEN = "I'll answer when this is written.";
const WORKING = 'Still working';
const NEEDS_SCREEN = 'Something needs an answer on screen.';

export interface UpdateHooks {
	/** Something may be said now. What may not be is dropped, and never said later. */
	mayTell(): boolean;
	/** The user's last words wait for the end of an answer that is being written. */
	waitsForAnswer(): boolean;
	/** The turn can't go on until something is answered that isn't asked aloud. */
	needsScreen(): boolean;
	tell(text: string): void;
}

export class WorkingUpdates {
	/** A turn whose reply is spoken runs, or is about to. */
	private going = false;
	private remark: ReturnType<typeof setTimeout> | undefined;
	private update: ReturnType<typeof setTimeout> | undefined;
	/** How many remarks there have been, to take them in turn. */
	private remarks = 0;
	/** How many updates there have been since a reply last said something. */
	private updates = 0;
	/** The tool calls that run, oldest first. */
	private readonly steps = new Map<string, CoreToolStepUpdate>();

	constructor(private readonly hooks: UpdateHooks) {}

	/** The user's words are on their way to the model. */
	asked(): void {
		this.going = true;
		this.answered();
		this.remark = setTimeout(() => this.sayRemark(), REMARK_AFTER);
		this.quiet();
	}

	/** A turn runs whose reply is spoken, whoever opened it. */
	began(): void {
		if (this.going) return;
		this.going = true;
		this.answered();
		this.quiet();
	}

	/** A sentence of the reply is said: the quiet starts over when it ends. */
	answered(): void {
		clearTimeout(this.remark);
		clearTimeout(this.update);
		this.updates = 0;
	}

	/** Nothing is being said any more. */
	quiet(): void {
		clearTimeout(this.update);
		if (!this.going) return;
		const after = UPDATE_AFTER[Math.min(this.updates, UPDATE_AFTER.length - 1)];
		this.update = setTimeout(() => this.sayUpdate(), after);
	}

	step(step: CoreToolStepUpdate): void {
		if (step.status === 'running' || step.status === 'progress') this.steps.set(step.stepId, step);
		else this.steps.delete(step.stepId);
	}

	/** Another model call starts, so every tool has ended. */
	round(): void {
		this.steps.clear();
	}

	/** The turn has ended, or its reply is no longer spoken. */
	over(): void {
		this.going = false;
		this.answered();
		this.round();
	}

	private sayRemark(): void {
		if (!this.hooks.mayTell()) return;
		if (this.hooks.waitsForAnswer()) return this.hooks.tell(WHEN_WRITTEN);
		this.hooks.tell(REMARKS[this.remarks++ % REMARKS.length]);
	}

	private sayUpdate(): void {
		if (!this.hooks.mayTell()) return this.quiet();
		this.updates++;
		if (this.hooks.needsScreen()) return this.hooks.tell(NEEDS_SCREEN);
		const step = [...this.steps.values()].at(-1);
		const doing = step && spokenStep(step.toolName, step.label ?? '');
		this.hooks.tell(doing ? `${WORKING}: ${doing}.` : `${WORKING}.`);
	}
}
