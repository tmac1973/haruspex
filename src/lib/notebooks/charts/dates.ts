/** Grouping a Date column by day, week, month or year, in local time. */
import { timeDay, timeMonday, timeMonth, timeYear } from 'd3-time';

export const DATE_UNITS = ['day', 'week', 'month', 'year'] as const;
export type DateUnit = (typeof DATE_UNITS)[number];

export const DATE_UNIT_LABELS: Record<DateUnit, string> = {
	day: 'Day',
	week: 'Week',
	month: 'Month',
	year: 'Year'
};

export function isDateUnit(v: unknown): v is DateUnit {
	return typeof v === 'string' && (DATE_UNITS as readonly string[]).includes(v);
}

const pad = (n: number) => String(n).padStart(2, '0');
const iso = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;

/** An ISO date (YYYY-MM-DD) as local midnight. */
export function localDate(isoDate: string): Date {
	const [y, m, d] = isoDate.split('-').map(Number);
	return new Date(y, m - 1, d);
}

export interface DateBucket {
	key: string;
	label: string;
	at: Date;
}

/** The bucket an ISO date falls in. Weeks start on Monday. */
export function dateBucket(isoDate: string, unit: DateUnit): DateBucket {
	const d = localDate(isoDate);
	switch (unit) {
		case 'day': {
			const at = timeDay.floor(d);
			return { key: iso(at), label: iso(at), at };
		}
		case 'week': {
			const at = timeMonday.floor(d);
			return { key: `w${iso(at)}`, label: `Week of ${iso(at)}`, at };
		}
		case 'month': {
			const at = timeMonth.floor(d);
			const label = at.toLocaleDateString(undefined, { month: 'short', year: 'numeric' });
			return { key: `${at.getFullYear()}-${pad(at.getMonth() + 1)}`, label, at };
		}
		case 'year': {
			const at = timeYear.floor(d);
			return { key: String(at.getFullYear()), label: String(at.getFullYear()), at };
		}
	}
}
