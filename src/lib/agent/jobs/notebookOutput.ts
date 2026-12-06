/**
 * A job's choice to save each run's results to a notebook by itself. Core's
 * runner does the saving. The choice is kept in the job's `type_config` under
 * `notebook_output`, the same key for every such type. A job that keeps one
 * notebook up to date also keeps its id there, under `notebook_output_id`,
 * once its first run has made it.
 */
export const NOTEBOOK_OUTPUT_KEY = 'notebook_output';
export const NOTEBOOK_ID_KEY = 'notebook_output_id';

/**
 * Off, a new notebook for each successful run, or one notebook each run
 * updates.
 */
export const NOTEBOOK_OUTPUT_MODES = ['off', 'new', 'one'] as const;
export type NotebookOutputMode = (typeof NOTEBOOK_OUTPUT_MODES)[number];

/** A stored value as a mode; anything else is off. */
export function parseNotebookOutput(raw: unknown): NotebookOutputMode {
	return NOTEBOOK_OUTPUT_MODES.includes(raw as NotebookOutputMode)
		? (raw as NotebookOutputMode)
		: 'off';
}

function configOf(typeConfig: string | null): Record<string, unknown> {
	if (!typeConfig) return {};
	try {
		const parsed: unknown = JSON.parse(typeConfig);
		return parsed && typeof parsed === 'object' && !Array.isArray(parsed)
			? (parsed as Record<string, unknown>)
			: {};
	} catch {
		return {};
	}
}

/**
 * Keys a run writes into its own job's `type_config`. The job editor's copy
 * may be older than the run, so its save keeps these from the stored job.
 */
const RUN_WRITTEN_KEYS = [NOTEBOOK_ID_KEY];

/** `next` (the editor's `type_config`) with the run-written keys `stored` holds. */
export function keepRunWritten(next: string | null, stored: string | null): string | null {
	const kept = configOf(stored);
	const keys = RUN_WRITTEN_KEYS.filter((k) => kept[k] !== undefined && kept[k] !== null);
	if (keys.length === 0) return next;
	return JSON.stringify({
		...configOf(next),
		...Object.fromEntries(keys.map((k) => [k, kept[k]]))
	});
}
