/** Slices of one value per label, with a legend of names and values. */
import { arc as d3arc, pie as d3pie } from 'd3-shape';
import type { Column } from '#lib/notebooks/columns.ts';
import type { ChartTypeDef, Mark } from '#lib/notebooks/charts/types.ts';
import { FONT_SIZE } from '#lib/notebooks/charts/axes.ts';
import { clip, valueText } from '#lib/notebooks/charts/format.ts';

/** Most slices; past it, the smallest fold into "Other". */
const MAX_SLICES = 8;

interface Slice {
	label: string;
	value: number;
	/** The "Other" slice that small slices fold into. */
	other?: boolean;
}

const foldedAt = (slices: Slice[]) => slices[slices.length - 1].other === true;

/** The largest `MAX_SLICES - 1` in their order, then "Other". */
export function foldSlices(slices: Slice[]): Slice[] {
	if (slices.length <= MAX_SLICES) return slices;
	const keep = new Set([...slices].sort((a, b) => b.value - a.value).slice(0, MAX_SLICES - 1));
	const kept = slices.filter((s) => keep.has(s));
	const rest = slices.filter((s) => !keep.has(s)).reduce((sum, s) => sum + s.value, 0);
	return [...kept, { label: 'Other', value: rest, other: true }];
}

export const pie: ChartTypeDef = {
	id: 'pie',
	label: 'Pie',
	groupBy: 'label',
	inputs: [
		{ key: 'label', label: 'Slices', accepts: ['text', 'status', 'date', 'checkbox'] },
		{
			key: 'value',
			label: 'Value',
			accepts: ['number', 'currency'],
			optionalWith: ['count'],
			min: 'nonnegative'
		}
	],
	build(data, box, theme) {
		const col = data.inputs.value as Column;
		const slices = foldSlices(
			data.records
				.map((r) => ({ label: r.label, value: Number(r.values.value) }))
				.filter((s) => Number.isFinite(s.value) && s.value > 0)
		);
		const total = slices.reduce((s, x) => s + x.value, 0);
		const marks: Mark[] = [];
		const tips: string[] = [];
		if (total <= 0) {
			marks.push({
				kind: 'text',
				x: box.width / 2,
				y: box.height / 2,
				text: 'Nothing above zero to draw.',
				fill: theme.muted,
				size: 12,
				anchor: 'middle'
			});
			return { width: box.width, height: box.height, marks, tips };
		}
		const legendW = Math.min(220, box.width * 0.45);
		const r = Math.max(20, Math.min(box.height / 2 - 10, (box.width - legendW - 32) / 2));
		const cx = r + 12;
		const cy = box.height / 2;
		const arcs = d3pie<Slice>()
			.sort(null)
			.value((s) => s.value)(slices);
		const arc = d3arc<(typeof arcs)[number]>().innerRadius(0).outerRadius(r);
		const folded = foldedAt(slices);
		const colourAt = (i: number) =>
			folded && i === slices.length - 1 ? theme.muted : theme.series[i % theme.series.length];
		const pct = (v: number) => `${Math.round((v / total) * 100)}%`;
		arcs.forEach((a, i) => {
			const d = arc(a);
			if (!d) return;
			tips.push(
				`${a.data.label} · ${col.name}: ${valueText(col, a.data.value)} (${pct(a.data.value)})`
			);
			marks.push({
				kind: 'path',
				d,
				at: { x: cx, y: cy },
				fill: colourAt(i),
				stroke: theme.background,
				strokeWidth: 2,
				tip: tips.length - 1
			});
		});
		const lx = cx + r + 20;
		const rowH = 18;
		const ly = cy - (slices.length * rowH) / 2 + rowH / 2;
		slices.forEach((s, i) => {
			const y = ly + i * rowH;
			marks.push({ kind: 'circle', cx: lx + 5, cy: y, r: 5, fill: colourAt(i) });
			marks.push({
				kind: 'text',
				x: lx + 16,
				y: y + 4,
				text: `${clip(s.label, 20)}  ${valueText(col, s.value)} · ${pct(s.value)}`,
				fill: theme.text,
				size: FONT_SIZE
			});
		});
		return { width: box.width, height: box.height, marks, tips };
	}
};
