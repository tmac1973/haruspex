import { describe, it, expect } from 'vitest';
import { dateBucket } from './dates';

describe('dateBucket', () => {
	it('keeps a day as itself', () => {
		expect(dateBucket('2026-11-29', 'day')).toMatchObject({
			key: '2026-11-29',
			label: '2026-11-29'
		});
	});

	it('puts a Sunday in the week of the Monday before', () => {
		const b = dateBucket('2026-11-29', 'week');
		expect(b.key).toBe('w2026-11-23');
		expect(b.label).toBe('Week of 2026-11-23');
	});

	it('puts a Monday in its own week', () => {
		expect(dateBucket('2026-11-23', 'week').key).toBe('w2026-11-23');
	});

	it('groups by month and year', () => {
		const m = dateBucket('2026-11-29', 'month');
		expect(m.key).toBe('2026-11');
		expect(m.label).toContain('2026');
		expect(m.at.getDate()).toBe(1);
		expect(dateBucket('2026-11-29', 'year')).toMatchObject({ key: '2026', label: '2026' });
	});

	it('handles a week across a year boundary', () => {
		expect(dateBucket('2027-01-01', 'week').key).toBe('w2026-12-28');
		expect(dateBucket('2026-12-31', 'year').key).toBe('2026');
		expect(dateBucket('2027-01-01', 'year').key).toBe('2027');
	});
});
