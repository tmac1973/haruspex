import { isTauri } from '@tauri-apps/api/core';
import { rpc } from '#lib/ipc/rpc.ts';
import type { ActiveJobRun } from '#lib/ipc/gen/ActiveJobRun.ts';

/**
 * All 13 job types owned by `haruspex-core::jobs` (8 unattended from Phase 07 +
 * 5 heavy multi-stage pipelines from Phase 10).
 */
export const RUST_OWNED_JOB_TYPES: ReadonlySet<string> = new Set([
	'research',
	'email_digest',
	'email_research',
	'news_digest',
	'camera_digest',
	'github_requests',
	'notebook_refresh',
	'audit',
	'autonomous_coding',
	'guided_planning',
	'asset_generation',
	'model_generation',
	'video_sequence'
]);

export function isRustJobsRuntime(): boolean {
	if (typeof window !== 'undefined' && '__e2e' in window) return false;
	return isTauri();
}

export function isRustOwnedJobType(jobType: string): boolean {
	return RUST_OWNED_JOB_TYPES.has(jobType);
}

export function shouldUseRustJobRunner(jobType: string): boolean {
	return isRustJobsRuntime() && isRustOwnedJobType(jobType);
}

export function runJobInRust(jobId: number, trigger?: string): Promise<number> {
	return rpc.jobs_run_now({ jobId, trigger: trigger ?? null });
}

export function cancelRustJobRun(runId: number): Promise<boolean> {
	return rpc.jobs_cancel_run({ runId });
}

export function listActiveRustJobRuns(): Promise<ActiveJobRun[]> {
	return rpc.jobs_list_active();
}

export function syncRustJobScheduler(): void {
	if (!isRustJobsRuntime()) return;
	void rpc.jobs_scheduler_sync().catch(() => {});
}
