/**
 * Follows the job runs `haruspex-core` owns (see `rustBridge.ts`), for the
 * Jobs and Home UI: each `jobProgress` event as it arrives, and the core's
 * own list of queued and running runs whenever that list changes: on start,
 * when a run is queued or ends, and after a gap in the events. Also the
 * events of a run's model turns, whose text the running step shows.
 */

import type { ActiveJobRun } from '#lib/ipc/gen/ActiveJobRun.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { isSettledStatus } from '#lib/agent/jobs/rustBridge.ts';
import { isJobTurnEvent, type JobTurnEvent } from '#lib/agent/jobs/coreStream.ts';
import {
	registerCoreEventListener,
	registerResyncListener
} from '#lib/stores/coreEventBridge.svelte.ts';
import { errMessage } from '#lib/utils/error.ts';

export type JobProgressEvent = Extract<CoreEvent, { type: 'jobProgress' }>;

export interface CoreJobRunsCallbacks {
	/** The core's queued and running runs, whenever the list changed. */
	onActiveRuns: (runs: ActiveJobRun[]) => void;
	/** One progress event, as it arrives. */
	onJobProgress: (event: JobProgressEvent) => void;
	/** A run ended: succeeded, failed or cancelled. */
	onRunSettled?: (event: JobProgressEvent) => void;
	/** One event of a run's model turn: a token, a new model call, its end. */
	onJobTurn?: (event: JobTurnEvent) => void;
}

export class CoreJobRunsDriver {
	private unsubEvents: (() => void) | null = null;
	private unsubResync: (() => void) | null = null;

	constructor(private callbacks: CoreJobRunsCallbacks) {}

	/** Start following, and read the list as it is now. */
	start(): void {
		if (this.unsubEvents) return;
		this.unsubEvents = registerCoreEventListener((event) => {
			if (isJobTurnEvent(event)) {
				this.callbacks.onJobTurn?.(event);
				return;
			}
			if (event.type !== 'jobProgress') return;
			this.callbacks.onJobProgress(event);
			const settled = isSettledStatus(event.status);
			if (settled) this.callbacks.onRunSettled?.(event);
			// A step's progress line changes nothing in the list.
			if (settled || event.status === 'queued') this.refresh();
		});
		this.unsubResync = registerResyncListener(() => this.refresh());
		this.refresh();
	}

	stop(): void {
		this.unsubEvents?.();
		this.unsubResync?.();
		this.unsubEvents = null;
		this.unsubResync = null;
	}

	private refresh(): void {
		void rpc
			.jobs_list_active()
			.then((runs) => this.callbacks.onActiveRuns(runs))
			.catch((e: unknown) => console.warn('The running jobs could not be listed:', errMessage(e)));
	}
}
