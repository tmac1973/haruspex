/**
 * Research by email on arrival: keeps Rust's inbox watchers
 * (`email_watch_set`) in step with the jobs that pick up on arrival, and
 * shows what each watcher is doing. When a watcher sees a request come in,
 * `haruspex-core` runs the job itself, with its follow-up runs
 * (`JobRunner::request_arrived`). The job's schedule stays the backup check.
 *
 * The main window calls `startEmailWatch` once and `syncEmailWatch` on every
 * settings or jobs change; only a change is pushed to Rust.
 */
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getJob, isJobsLoaded, loadJobs, type JobSummary } from '#lib/stores/jobs.svelte.ts';
import type { EmailAccount } from '#lib/stores/settings.ts';
import {
	parseEmailResearchConfig,
	type EmailResearchConfig
} from '#lib/agent/jobs/types/email-research/config.ts';
import type { EmailWatchEntry } from '#lib/ipc/gen/EmailWatchEntry.ts';
import type { EmailWatchState } from '#lib/ipc/gen/EmailWatchState.ts';
import type { EmailWatchStatus } from '#lib/ipc/gen/EmailWatchStatus.ts';
import { logDebug } from '#lib/debugLog.ts';
import { errMessage } from '#lib/utils/error.ts';

/** Job id → its watcher's state, as Rust last reported it. */
let states = $state<Record<number, EmailWatchState>>({});

/** What the job's inbox watcher is doing, or null when it has none. */
export function emailWatchState(jobId: number): EmailWatchState | null {
	return states[jobId] ?? null;
}

function setStates(list: EmailWatchStatus[]): void {
	states = Object.fromEntries(list.map((s) => [s.jobId, s.state]));
}

/**
 * The entries to watch: jobs that pick up on arrival, with a phrase, on an
 * account that is on and may send. One per account, the lowest job id, as a
 * run allows.
 */
export function watchEntries(
	jobs: { id: number; config: EmailResearchConfig }[],
	accounts: EmailAccount[]
): EmailWatchEntry[] {
	const out: EmailWatchEntry[] = [];
	for (const { id, config } of [...jobs].sort((a, b) => a.id - b.id)) {
		if (config.pickup !== 'arrival' || !config.phrase.trim()) continue;
		const account = accounts.find((a) => a.id === config.accountId);
		if (!account || !account.enabled || !account.sendEnabled) continue;
		if (out.some((e) => e.account.id === account.id)) continue;
		out.push({ jobId: id, account, phrase: config.phrase.trim() });
	}
	return out;
}

/** Job id → its config, read once per save (`updated_at`). A cache, not UI state. */
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const configs = new Map<number, { updatedAt: number; config: EmailResearchConfig }>();
let lastKey: string | null = null;
let syncs = 0;

/** Push the watched jobs to Rust if they changed since the last push. */
export async function syncEmailWatch(jobs: JobSummary[], accounts: EmailAccount[]): Promise<void> {
	const mine = ++syncs;
	const wanted: { id: number; config: EmailResearchConfig }[] = [];
	for (const summary of jobs) {
		if (summary.job_type !== 'email_research') continue;
		let cached = configs.get(summary.id);
		if (!cached || cached.updatedAt !== summary.updated_at) {
			const job = await getJob(summary.id);
			if (!job) continue;
			cached = { updatedAt: summary.updated_at, config: parseEmailResearchConfig(job.type_config) };
			configs.set(summary.id, cached);
		}
		wanted.push({ id: summary.id, config: cached.config });
	}
	// A later call saw newer jobs or settings.
	if (mine !== syncs) return;
	const entries = watchEntries(wanted, accounts);
	// Nothing to start, and nothing started yet to stop.
	if (lastKey === null && entries.length === 0) return;
	const key = JSON.stringify(entries);
	if (key === lastKey) return;
	lastKey = key;
	try {
		setStates(await invoke<EmailWatchStatus[]>('email_watch_set', { entries }));
	} catch (e) {
		// Try again on the next change.
		if (lastKey === key) lastKey = null;
		logDebug('jobs', 'Email watch failed', { error: errMessage(e) });
	}
}

let started = false;

/** Listen for the watchers' states. Main window only, once. */
export function startEmailWatch(): void {
	if (started) return;
	started = true;
	if (!isJobsLoaded()) void loadJobs();
	void listen<EmailWatchStatus[]>('email://watch-status', (e) => setStates(e.payload)).catch(
		(e: unknown) => logDebug('jobs', 'Email watch listening failed', { error: errMessage(e) })
	);
}

/** For tests. */
export function _resetEmailWatchForTests(): void {
	configs.clear();
	lastKey = null;
	syncs = 0;
	states = {};
	started = false;
}
