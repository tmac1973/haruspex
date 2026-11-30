/**
 * The chart types, in the order the settings and the agent tool list them.
 * A new chart type is one module in `types/` and one line here.
 */
import type { ChartTypeDef } from '#lib/notebooks/charts/types.ts';
import { bar } from '#lib/notebooks/charts/types/bar.ts';
import { line } from '#lib/notebooks/charts/types/line.ts';
import { pie } from '#lib/notebooks/charts/types/pie.ts';
import { scatter } from '#lib/notebooks/charts/types/scatter.ts';
import { bubble } from '#lib/notebooks/charts/types/bubble.ts';

const TYPES: ChartTypeDef[] = [bar, line, pie, scatter, bubble];

export function chartTypes(): ChartTypeDef[] {
	return TYPES;
}

export function chartType(id: string): ChartTypeDef | undefined {
	return TYPES.find((t) => t.id === id);
}
