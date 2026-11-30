/** Numbers and dates as a chart's axes and tooltips show them. */
import { formatCell, type Column } from '#lib/notebooks/columns.ts';
import { labelText } from '#lib/notebooks/charts/data.ts';

/** A value in a tooltip, the way the table shows it. */
export function valueText(column: Column, value: number | string | null): string {
	if (value === null) return '—';
	if (typeof value === 'string') return value;
	if (column.type === 'date') return labelText(column, value);
	return formatCell(column, value);
}

/** An axis tick: compact from 10,000 up, currency keeping its symbol. */
export function tickText(column: Column | undefined, value: number, top: number): string {
	const compact = Math.abs(top) >= 10_000;
	const opts: Intl.NumberFormatOptions = compact
		? { notation: 'compact', maximumFractionDigits: 1 }
		: { maximumFractionDigits: 2 };
	if (column?.type === 'currency') {
		try {
			return value.toLocaleString(undefined, {
				...opts,
				style: 'currency',
				currency: column.currency || 'USD',
				minimumFractionDigits: 0
			});
		} catch {
			/* an unknown currency code: plain number */
		}
	}
	return value.toLocaleString(undefined, opts);
}

/** A date tick, as coarse as the span needs. */
export function dateTick(ms: number, spanMs: number): string {
	const d = new Date(ms);
	const day = 86_400_000;
	if (spanMs > 3 * 365 * day) return String(d.getFullYear());
	if (spanMs > 90 * day)
		return d.toLocaleDateString(undefined, { month: 'short', year: 'numeric' });
	return d.toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
}

/** Roughly how wide `text` draws at `size` px, without a DOM. */
export function textWidth(text: string, size = 11): number {
	return text.length * size * 0.6;
}

/** `text` cut to `max` characters with an ellipsis. */
export function clip(text: string, max = 18): string {
	return text.length > max ? `${text.slice(0, max - 1)}…` : text;
}
