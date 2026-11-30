/** How a chart sums up the rows of one group. */
import { max, mean, median, min, sum } from 'd3-array';

export const SUMMARIES = ['sum', 'count', 'average', 'min', 'max', 'median'] as const;
export type Summary = (typeof SUMMARIES)[number];

export const SUMMARY_LABELS: Record<Summary, string> = {
	sum: 'Sum',
	count: 'Count',
	average: 'Average',
	min: 'Min',
	max: 'Max',
	median: 'Median'
};

export function isSummary(v: unknown): v is Summary {
	return typeof v === 'string' && (SUMMARIES as readonly string[]).includes(v);
}

/**
 * `values` summed up. `rows` is the group's row count, numbers or not, which
 * `count` returns. An empty list is null, except for `sum` and `count` (0).
 */
export function summarise(kind: Summary, values: number[], rows: number): number | null {
	switch (kind) {
		case 'count':
			return rows;
		case 'sum':
			return sum(values);
		case 'average':
			return mean(values) ?? null;
		case 'min':
			return min(values) ?? null;
		case 'max':
			return max(values) ?? null;
		case 'median':
			return median(values) ?? null;
	}
}
