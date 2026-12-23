import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/svelte';
import { tick } from 'svelte';
import type { HomeCard } from '#lib/ipc/gen/HomeCard.ts';
import type { Meeting } from '#lib/home/meetings.ts';

const m = vi.hoisted(() => ({ error: null as string | null }));
vi.mock('#lib/home/fetchedCardState.svelte.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/home/fetchedCardState.svelte.ts')>()),
	getCardError: () => m.error
}));

import MeetingsCard from './MeetingsCard.svelte';

const NOW = new Date(2026, 10, 2, 10, 0);
const at = (hour: number, minute = 0) => new Date(2026, 10, 2, hour, minute).toISOString();

const meeting = (over: Partial<Meeting> = {}): Meeting => ({
	uid: 'sync@example.com',
	accountId: 'work',
	summary: 'Design sync',
	start: at(11),
	end: at(12),
	allDay: false,
	location: null,
	organizer: null,
	attendees: [],
	joinUrl: null,
	...over
});

function show(events: Meeting[], problems: string[] = []) {
	const card = {
		id: 'c1',
		card_type: 'upcoming_meetings',
		config: '{"hours":12}',
		last_result: JSON.stringify({ events, problems })
	} as unknown as HomeCard;
	return render(MeetingsCard, { card });
}

describe('MeetingsCard', () => {
	beforeEach(() => {
		vi.useFakeTimers();
		vi.setSystemTime(NOW);
		m.error = null;
	});
	afterEach(() => vi.useRealTimers());

	it('shows a meeting that is in two calendars, of two accounts or of one', () => {
		show([meeting(), meeting({ accountId: 'home' }), meeting()]);
		expect(screen.getAllByText('Design sync')).toHaveLength(3);
	});

	it('shows two problems that read the same', () => {
		show([], ['Google: moved', 'Google: moved']);
		expect(screen.getAllByText('Google: moved')).toHaveLength(2);
	});

	it('moves a meeting to Now when it starts, and drops it when it ends', async () => {
		show([meeting({ start: at(10, 5), end: at(10, 30) })]);
		expect(screen.getByText('Later today')).toBeTruthy();
		vi.advanceTimersByTime(6 * 60_000);
		await tick();
		expect(screen.getByText('Now')).toBeTruthy();
		vi.advanceTimersByTime(25 * 60_000);
		await tick();
		expect(screen.queryByText('Design sync')).toBeNull();
		expect(screen.getByText('Nothing in the next 12 hours.')).toBeTruthy();
	});

	it('does not say the day is free when the last read failed', () => {
		m.error = 'offline';
		show([meeting({ start: at(8), end: at(9) })]);
		expect(screen.getByText('offline')).toBeTruthy();
		expect(screen.queryByText(/Nothing in the next/)).toBeNull();
	});
});
