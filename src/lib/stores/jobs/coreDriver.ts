/**
 * `haruspex-core` Jobs & Home dashboard driver.
 *
 * Delegates all 13 job types to `rpc.jobs_*`, fetches consolidated Home
 * snapshots via `rpc.home_snapshot()`, and reacts to `CoreEvent::JobProgress`
 * and `ResyncRequired` events from `coreEventBridge`.
 */

import type { ActiveJobRun } from '#lib/ipc/gen/ActiveJobRun.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import type { HomeDashboardSnapshot } from '#lib/ipc/gen/HomeDashboardSnapshot.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import {
	registerCoreEventListener,
	registerResyncListener
} from '#lib/stores/coreEventBridge.svelte.ts';

export interface CoreJobsHomeCallbacks {
	onSnapshot?: (snapshot: HomeDashboardSnapshot) => void;
	onActiveRuns?: (runs: ActiveJobRun[]) => void;
	onJobProgress?: (event: Extract<CoreEvent, { type: 'jobProgress' }>) => void;
}

export class CoreJobsHomeDriver {
	private unsubEvents: (() => void) | null = null;
	private unsubResync: (() => void) | null = null;

	constructor(private callbacks: CoreJobsHomeCallbacks) {}

	start(): void {
		if (this.unsubEvents) return;
		this.unsubEvents = registerCoreEventListener((event) => {
			if (event.type === 'jobProgress') {
				this.callbacks.onJobProgress?.(event);
				void this.refreshActiveRuns().catch(() => {});
				if (
					event.status === 'completed' ||
					event.status === 'failed' ||
					event.status === 'cancelled'
				) {
					void this.refreshHome().catch(() => {});
				}
			} else if (event.type === 'turnComplete') {
				void this.refreshHome().catch(() => {});
			}
		});
		this.unsubResync = registerResyncListener(() => {
			void this.refreshAll().catch(() => {});
		});
	}

	stop(): void {
		this.unsubEvents?.();
		this.unsubResync?.();
		this.unsubEvents = null;
		this.unsubResync = null;
	}

	async runJobNow(jobId: number): Promise<number> {
		const runId = await rpc.jobs_run_now({ jobId });
		await this.refreshActiveRuns();
		return runId;
	}

	async cancelRun(runId: number): Promise<boolean> {
		const ok = await rpc.jobs_cancel_run({ runId });
		await this.refreshActiveRuns();
		return ok;
	}

	async refreshActiveRuns(): Promise<ActiveJobRun[]> {
		const runs = await rpc.jobs_list_active();
		this.callbacks.onActiveRuns?.(runs);
		return runs;
	}

	async refreshHome(): Promise<HomeDashboardSnapshot> {
		const snap = await rpc.home_snapshot();
		this.callbacks.onSnapshot?.(snap);
		return snap;
	}

	async refreshAll(): Promise<void> {
		await Promise.all([this.refreshActiveRuns(), this.refreshHome()]);
	}
}
