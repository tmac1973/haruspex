import { getJobType } from '#lib/agent/jobs/types/index.ts';
import type { JobType } from '#lib/stores/jobs.svelte.ts';
import { getLiveSettings } from '#lib/stores/settings.ts';

/** Save a finished run's results as notebook cards (see `notebookCards` on its type). */
export function saveRunToNotebook(e: MouseEvent, run: { id: number; jobType: JobType }): void {
	const btn = e.currentTarget as HTMLElement;
	const r = btn.getBoundingClientRect();
	void import('#lib/notebooks/capture.ts').then((m) =>
		m.captureRunResult(run, { x: r.left, y: r.bottom }, btn)
	);
}

/** Whether Save to notebook is offered: notebooks are on and the type makes cards. */
export function offersJobNotebook(jobType: JobType | undefined): boolean {
	const s = getLiveSettings();
	return s.notebooksTab && !s.leanMode && !!jobType && !!getJobType(jobType)?.notebookCards;
}
