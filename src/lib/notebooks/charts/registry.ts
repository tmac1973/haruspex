/**
 * The chart types, in the order the settings and the agent tool list them.
 * A new chart type is one module in `types/` and one line here.
 */
import type { ChartTypeDef } from '#lib/notebooks/charts/types.ts';

const TYPES: ChartTypeDef[] = [];

export function chartTypes(): ChartTypeDef[] {
	return TYPES;
}

export function chartType(id: string): ChartTypeDef | undefined {
	return TYPES.find((t) => t.id === id);
}
