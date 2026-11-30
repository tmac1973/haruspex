/** The sentence a chart shows in place of itself when it can't draw. */
import type { Problem } from '#lib/notebooks/charts/types.ts';

export interface ChartProblem {
	problem: Problem;
	/** The missing column's or table's last known name, or the input's label. */
	name?: string;
}

export function problemText(p: ChartProblem): string {
	switch (p.problem) {
		case 'no-table':
			return 'Add a table card first.';
		case 'table-deleted':
			return p.name ? `Its table “${p.name}” was deleted.` : 'Its table was deleted.';
		case 'missing-column':
			return `Column “${p.name ?? '?'}” was deleted.`;
		case 'needs-input':
			return `Pick a column for ${p.name ?? 'the chart'}.`;
		case 'no-rows':
			return 'No rows to chart yet.';
		case 'unknown-type':
			return 'This chart type needs a newer Haruspex.';
	}
}
