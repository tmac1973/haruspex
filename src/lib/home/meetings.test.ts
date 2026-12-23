import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { allInvokeArgs, invokeRouter } from '#lib/testing/invoke.ts';

const dav = vi.hoisted(() => ({
	accounts: [
		{ id: 'work', label: 'Work' },
		{ id: 'home', label: 'Home' }
	] as { id: string; label: string }[],
	servers: [] as unknown[]
}));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({ proxy: null, integrations: { mcp: { servers: dav.servers } } }),
		enabledDavAccounts: () => dav.accounts
	})
);

const googleServer = {
	id: 'gcal',
	enabled: true,
	source: {
		kind: 'remote',
		url: 'https://calendarmcp.googleapis.com/mcp/v1',
		entryId: 'google-calendar'
	}
};

/** A `list_events` reply, as the live server sends it: the events under `events`. */
const googleReply = (events: unknown[]) => {
	const reply = { summary: 'me@example.com', timeZone: 'America/Chicago', events };
	return {
		type: 'complete',
		content: [{ type: 'text', text: JSON.stringify(reply) }],
		structuredContent: reply,
		isError: false
	};
};

import { fetchMeetings, groupOf, joinUrl, type Meeting } from './meetings';

describe('joinUrl', () => {
	it.each([
		'https://meet.google.com/abc-defg-hij',
		'https://us02web.zoom.us/j/123',
		'https://teams.microsoft.com/l/meetup-join/x',
		'https://teams.live.com/meet/9',
		'https://acme.webex.com/meet/pat',
		'https://whereby.com/standup',
		'https://meet.jit.si/Room'
	])('finds %s', (url) => {
		expect(joinUrl(`Call: ${url} (dial-in below)`, null)).toBe(url);
	});

	it('looks in the description when the location has none', () => {
		expect(joinUrl('Room 4', 'Join at https://meet.google.com/x-y-z')).toBe(
			'https://meet.google.com/x-y-z'
		);
	});

	it('stops at a backslash, which no link contains', () => {
		expect(joinUrl(null, 'https://us02web.zoom.us/j/123\\nMeeting ID: 123')).toBe(
			'https://us02web.zoom.us/j/123'
		);
	});

	it('ignores plain locations, other sites, and http links', () => {
		expect(joinUrl('Café on Main St', null)).toBeNull();
		expect(joinUrl('https://example.com/agenda', 'http://meet.google.com/a')).toBeNull();
		expect(joinUrl('https://zoom.us.evil.example/j/1', null)).toBeNull();
	});
});

describe('groupOf', () => {
	const now = new Date(2026, 10, 2, 10, 0);
	const at = (h: number, dayOffset = 0): Meeting =>
		({
			start: new Date(2026, 10, 2 + dayOffset, h).toISOString(),
			end: new Date(2026, 10, 2 + dayOffset, h + 1).toISOString()
		}) as Meeting;

	it('sorts by the local day', () => {
		expect(groupOf(at(10, 0), now)).toBe('Now');
		expect(groupOf(at(15, 0), now)).toBe('Later today');
		expect(groupOf(at(9, 1), now)).toBe('Tomorrow');
		expect(groupOf(at(9, 2), now)).toBe('Later');
	});

	it('gives no heading to a meeting that has ended', () => {
		expect(groupOf(at(9, 0), now)).toBeNull();
		expect(groupOf(at(15, -1), now)).toBeNull();
	});
});

describe('fetchMeetings', () => {
	const now = Date.parse('2026-11-02T10:00:00Z');
	const event = (uid: string, start: string, end: string, status: string | null = null) => ({
		accountId: 'work',
		accountLabel: 'Work',
		calendarName: 'Main',
		uid,
		summary: uid,
		description: null,
		location: null,
		start,
		end,
		timeZone: null,
		allDay: false,
		organizer: null,
		attendees: [],
		recurring: false,
		status
	});

	beforeEach(() => {
		vi.mocked(invoke).mockReset();
		dav.accounts = [
			{ id: 'work', label: 'Work' },
			{ id: 'home', label: 'Home' }
		];
		dav.servers = [];
	});

	it('asks for the next hours of the chosen accounts and drops cancelled and ended events', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				dav_list_events: () => ({
					events: [
						event('later', '2026-11-02T13:00:00Z', '2026-11-02T14:00:00Z'),
						event('ended', '2026-11-02T08:00:00Z', '2026-11-02T09:00:00Z'),
						event('soon', '2026-11-02T11:00:00Z', '2026-11-02T12:00:00Z'),
						event('off', '2026-11-02T12:00:00Z', '2026-11-02T13:00:00Z', 'CANCELLED')
					],
					problems: ['Home: login failed']
				})
			})
		);
		const out = await fetchMeetings({ hours: 6, accountIds: ['work'] }, now);
		const [args] = allInvokeArgs<{ accounts: unknown[]; start: string; end: string }>(
			vi.mocked(invoke)
		);
		expect(args.accounts).toEqual([{ id: 'work', label: 'Work' }]);
		expect(args.start).toBe('2026-11-02T10:00:00.000Z');
		expect(args.end).toBe('2026-11-02T16:00:00.000Z');
		expect(out.events.map((e) => e.uid)).toEqual(['soon', 'later']);
		expect(out.problems).toEqual(['Home: login failed']);
	});

	it('reads every account when none is chosen, and says when there is none', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({ dav_list_events: { events: [], problems: [] } })
		);
		await fetchMeetings({ hours: 6, accountIds: [] }, now);
		expect(allInvokeArgs<{ accounts: unknown[] }>(vi.mocked(invoke))[0].accounts).toHaveLength(2);

		await expect(fetchMeetings({ hours: 6, accountIds: ['gone'] }, now)).rejects.toThrow(
			/Settings → Integrations/
		);
	});

	it('reads Google Calendar through the Workspace card, merged with the accounts', async () => {
		dav.servers = [googleServer];
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				dav_list_events: {
					events: [event('dav', '2026-11-02T12:00:00Z', '2026-11-02T13:00:00Z')],
					problems: []
				},
				mcp_call_tool: googleReply([
					{
						id: 'g1',
						iCalUID: 'g1@google.com',
						summary: 'Standup',
						start: { dateTime: '2026-11-02T11:00:00Z' },
						end: { dateTime: '2026-11-02T11:15:00Z' },
						conferenceUrl: 'https://meet.google.com/abc-defg-hij',
						conferenceData: {
							solutionName: 'Google Meet',
							videoEntryPoint: { uri: 'https://meet.google.com/abc-defg-hij' }
						},
						attendees: [{ email: 'pat@example.com' }, { displayName: 'Room' }]
					},
					{ id: 'g2', status: 'cancelled', start: { dateTime: '2026-11-02T11:30:00Z' } },
					{
						id: 'g3',
						summary: 'Past the window',
						start: { dateTime: '2026-11-03T11:00:00Z' },
						end: { dateTime: '2026-11-03T12:00:00Z' }
					}
				])
			})
		);
		const out = await fetchMeetings({ hours: 6, accountIds: [] }, now);
		expect(out.events.map((e) => e.uid)).toEqual(['g1@google.com', 'dav']);
		const standup = out.events[0];
		expect(standup.accountId).toBe('google-calendar');
		expect(standup.joinUrl).toBe('https://meet.google.com/abc-defg-hij');
		expect(standup.attendees).toEqual(['pat@example.com']);

		const call = vi.mocked(invoke).mock.calls.find((c) => c[0] === 'mcp_call_tool')?.[1] as {
			id: string;
			name: string;
			arguments: { startTime: string; endTime: string };
		};
		expect(call.id).toBe('gcal');
		expect(call.name).toBe('list_events');
		// Local time with no offset, as the tool asks.
		expect(call.arguments.startTime).toMatch(/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}$/);
	});

	it('reads only Google when it is the one calendar picked', async () => {
		dav.servers = [googleServer];
		vi.mocked(invoke).mockImplementation(invokeRouter({ mcp_call_tool: googleReply([]) }));
		await fetchMeetings({ hours: 6, accountIds: ['google-calendar'] }, now);
		expect(vi.mocked(invoke).mock.calls.map((c) => c[0])).toEqual(['mcp_call_tool']);
	});

	it('keeps the accounts when Google fails, and names it', async () => {
		dav.servers = [googleServer];
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				dav_list_events: { events: [], problems: [] },
				mcp_call_tool: () => Promise.reject(new Error('SIGN_IN_REQUIRED'))
			})
		);
		const out = await fetchMeetings({ hours: 6, accountIds: [] }, now);
		expect(out.problems).toEqual(['Google Calendar: SIGN_IN_REQUIRED']);
	});

	it('fails the card when Google is the only calendar and it fails', async () => {
		dav.accounts = [];
		dav.servers = [googleServer];
		vi.mocked(invoke).mockImplementation(
			invokeRouter({ mcp_call_tool: () => Promise.reject(new Error('offline')) })
		);
		await expect(fetchMeetings({ hours: 6, accountIds: [] }, now)).rejects.toThrow(
			'Google Calendar: offline'
		);
	});

	it('reads an all-day Google event as local midnight', async () => {
		dav.accounts = [];
		dav.servers = [googleServer];
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				mcp_call_tool: googleReply([
					{
						id: 'd',
						summary: 'Holiday',
						start: { date: '2026-11-02' },
						end: { date: '2026-11-03' }
					}
				])
			})
		);
		const [day] = (await fetchMeetings({ hours: 6, accountIds: [] }, now)).events;
		expect(day.allDay).toBe(true);
		expect(day.start).toBe(new Date(2026, 10, 2).toISOString());
	});

	it('lists each occurrence of a recurring Google event', async () => {
		dav.accounts = [];
		dav.servers = [googleServer];
		const occurrence = (at: string) => ({
			id: `4ode_${at}`,
			status: 'confirmed',
			summary: 'Daily',
			start: { dateTime: at, timeZone: 'America/Chicago' },
			end: { dateTime: at.replace('T10', 'T11'), timeZone: 'America/Chicago' },
			recurringEventId: '4ode',
			conferenceData: {}
		});
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				mcp_call_tool: googleReply([
					occurrence('2026-11-02T10:00:00-06:00'),
					occurrence('2026-11-03T10:00:00-06:00')
				])
			})
		);
		const out = await fetchMeetings({ hours: 48, accountIds: [] }, now);
		expect(out.events.map((e) => e.uid)).toEqual([
			'4ode_2026-11-02T10:00:00-06:00',
			'4ode_2026-11-03T10:00:00-06:00'
		]);
		expect(out.events[0].joinUrl).toBeNull();
	});
});
