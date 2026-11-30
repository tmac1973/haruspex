/** Scatter with a third number as each bubble's area. */
import type { ChartTypeDef } from '#lib/notebooks/charts/types.ts';
import { buildPoints, scatter } from '#lib/notebooks/charts/types/scatter.ts';

export const bubble: ChartTypeDef = {
	id: 'bubble',
	label: 'Bubble',
	groupBy: null,
	inputs: [
		scatter.inputs[0],
		scatter.inputs[1],
		{ key: 'size', label: 'Size', accepts: ['number', 'currency'], min: 'positive' },
		scatter.inputs[2]
	],
	build: (data, box, theme) => buildPoints(data, box, theme, true)
};
