/**
 * The pictures of a notebook's charts for an export: each chart card drawn
 * from its table's current rows, light, at the export size, as a PNG. A
 * chart that can't draw gets the sentence it shows on its card instead.
 */
import type { NotebookCard, NotebookDetail, NotebookRow } from '#lib/notebooks/api.ts';
import { parseSpec } from '#lib/notebooks/charts/spec.ts';
import { EXPORT_BOX, buildChart, tableOf } from '#lib/notebooks/charts/model.ts';
import { LIGHT_THEME } from '#lib/notebooks/charts/theme.ts';
import { problemText } from '#lib/notebooks/charts/problems.ts';
import { svgToPng } from '#lib/notebooks/charts/png.ts';
import type { ExportFile } from '#lib/notebooks/toMarkdown.ts';

/** Card id → its picture, or why there is none. */
export type ChartImages = Map<string, ExportFile | string>;

export async function chartImages(
	detail: NotebookDetail,
	rowsOf: (c: NotebookCard) => NotebookRow[]
): Promise<ChartImages> {
	const out: ChartImages = new Map();
	for (const card of detail.cards.filter((c) => c.kind === 'chart' && c.deleted_at === null)) {
		const spec = parseSpec(card.meta);
		const table = tableOf(spec, detail.cards);
		const title = card.title || 'Chart';
		const r = buildChart(table, table ? rowsOf(table) : [], spec, EXPORT_BOX, LIGHT_THEME, title);
		if (!r.svg) {
			out.set(card.id, problemText(r.problem ?? { problem: 'no-rows' }));
			continue;
		}
		try {
			const dataUrl = await svgToPng(r.svg, EXPORT_BOX.width, EXPORT_BOX.height);
			out.set(card.id, { name: `${title}.png`, dataUrl, mime: 'image/png' });
		} catch (e) {
			console.warn('notebook export: a chart could not be drawn', e);
			out.set(card.id, 'The chart could not be drawn as a picture.');
		}
	}
	return out;
}
