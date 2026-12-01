/**
 * Shared reactive loader for Home request cards (EmailRequestsCard,
 * GitHubRequestsCard): reloads parsed job config whenever the job is saved,
 * and reloads the latest request rows whenever the job's latest run changes.
 */
import type { LatestRun } from '#lib/home/latestRun.svelte.ts';
import { getJob, getJobs } from '#lib/stores/jobs.svelte.ts';
import { errMessage } from '#lib/utils/error.ts';

export interface RequestCardOptions<TConfig, TRow> {
	getJobId: () => number | null;
	getLatestRun: () => LatestRun | null;
	parseConfig: (typeConfig: string | null) => TConfig;
	loadRows: (jobId: number, limit: number) => Promise<TRow[]>;
	warnLabel: string;
	limit?: number;
}

export interface RequestCardState<TConfig, TRow> {
	readonly config: TConfig | null;
	readonly rows: TRow[] | null;
	readonly readError: string | null;
}

export function createRequestCardState<TConfig, TRow>(
	options: RequestCardOptions<TConfig, TRow>
): RequestCardState<TConfig, TRow> {
	const limit = options.limit ?? 20;

	let config = $state<TConfig | null>(null);
	const jobSaved = $derived.by(() => {
		const id = options.getJobId();
		return getJobs().find((j) => j.id === id)?.updated_at;
	});
	$effect(() => {
		const id = options.getJobId();
		void jobSaved;
		if (id === null) return;
		let live = true;
		void getJob(id)
			.then((job) => {
				if (live && job) config = options.parseConfig(job.type_config);
			})
			.catch((e: unknown) => console.warn(`${options.warnLabel}: reading the job failed`, e));
		return () => {
			live = false;
		};
	});

	let rows = $state<TRow[] | null>(null);
	let readError = $state<string | null>(null);
	const runKey = $derived.by(() => {
		const latest = options.getLatestRun()?.latest;
		return `${latest?.id ?? ''}:${latest?.status ?? ''}`;
	});
	$effect(() => {
		const id = options.getJobId();
		void runKey;
		if (id === null) return;
		let live = true;
		void options
			.loadRows(id, limit)
			.then((loaded) => {
				if (!live) return;
				rows = loaded;
				readError = null;
			})
			.catch((e: unknown) => {
				if (live) readError = errMessage(e);
			});
		return () => {
			live = false;
		};
	});

	return {
		get config() {
			return config;
		},
		get rows() {
			return rows;
		},
		get readError() {
			return readError;
		}
	};
}
