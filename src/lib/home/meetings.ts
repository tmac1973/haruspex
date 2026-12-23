/**
 * Upcoming meetings for Home: the next few hours of the user's calendars,
 * read with no model: CalDAV accounts and calendar links with the same
 * command the calendar tools use, and Google Calendar through the Google
 * Workspace card's Calendar MCP server (`googleCalendar.ts`).
 */
import { invoke } from '@tauri-apps/api/core';
import type { CalendarEvent } from '#lib/ipc/gen/CalendarEvent.ts';
import type { CalendarQueryResult } from '#lib/ipc/gen/CalendarQueryResult.ts';
import { enabledDavAccounts, getSettings } from '#lib/stores/settings.ts';
import { errMessage } from '#lib/utils/error.ts';
import {
	GOOGLE_CALENDAR_SOURCE,
	fetchGoogleMeetings,
	googleCalendarServer
} from '#lib/home/googleCalendar.ts';

export interface MeetingsConfig {
	/** How far ahead to look. */
	hours: number;
	/** The calendar accounts to read, Google Calendar's as `GOOGLE_CALENDAR_SOURCE`;
	 *  empty reads every enabled one. */
	accountIds: string[];
}

export const DEFAULT_MEETING_HOURS = 12;

export interface Meeting {
	uid: string;
	accountId: string;
	summary: string;
	/** RFC 3339, in the user's zone. */
	start: string;
	end: string;
	allDay: boolean;
	location: string | null;
	organizer: string | null;
	attendees: string[];
	/** A video call link from the location or description, when there is one. */
	joinUrl: string | null;
}

export interface MeetingsResult {
	events: Meeting[];
	/** Accounts that could not be read, named. */
	problems: string[];
}

/** Hosts whose links are video calls a Join button can open. */
const JOIN_HOSTS = [
	'meet.google.com',
	'zoom.us',
	'teams.microsoft.com',
	'teams.live.com',
	'webex.com',
	'whereby.com',
	'meet.jit.si'
];

function isJoinHost(host: string): boolean {
	return JOIN_HOSTS.some((h) => host === h || host.endsWith(`.${h}`));
}

/** The first https video-call link in the location, then the description. */
export function joinUrl(location: string | null, description: string | null): string | null {
	for (const text of [location, description]) {
		for (const match of text?.matchAll(/https:\/\/[^\s<>"')\\]+/g) ?? []) {
			try {
				if (isJoinHost(new URL(match[0]).hostname.toLowerCase())) return match[0];
			} catch {
				// Not a URL after all; look at the next one.
			}
		}
	}
	return null;
}

function meetingOf(e: CalendarEvent): Meeting {
	return {
		uid: e.uid,
		accountId: e.accountId,
		summary: e.summary,
		start: e.start,
		end: e.end,
		allDay: e.allDay,
		location: e.location,
		organizer: e.organizer,
		attendees: e.attendees,
		joinUrl: joinUrl(e.location, e.description)
	};
}

function localZone(): string {
	try {
		return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC';
	} catch {
		return 'UTC';
	}
}

/** The next `hours` of events, soonest first, without cancelled ones. */
export async function fetchMeetings(
	config: MeetingsConfig,
	now = Date.now()
): Promise<MeetingsResult> {
	const picked = (id: string) => config.accountIds.length === 0 || config.accountIds.includes(id);
	const accounts = enabledDavAccounts().filter((a) => picked(a.id));
	const google = picked(GOOGLE_CALENDAR_SOURCE) ? googleCalendarServer() : null;
	if (accounts.length === 0 && !google) {
		throw new Error(
			'No calendar is on. Add one in Settings → Integrations, or Google Workspace in Settings → MCP servers.'
		);
	}
	const start = new Date(now);
	const end = new Date(now + config.hours * 3_600_000);
	const zone = localZone();
	const [dav, fromGoogle] = await Promise.all([
		accounts.length === 0
			? Promise.resolve<CalendarQueryResult>({ events: [], problems: [] })
			: invoke<CalendarQueryResult>('dav_list_events', {
					accounts,
					start: start.toISOString(),
					end: end.toISOString(),
					calendar: null,
					timeZone: zone,
					proxy: getSettings().proxy
				}),
		google
			? fetchGoogleMeetings(google, start, end, zone, joinUrl).then(
					(events) => ({ events, problem: null }),
					(e: unknown) => ({
						events: [] as Meeting[],
						problem: `Google Calendar: ${errMessage(e)}`
					})
				)
			: Promise.resolve({ events: [] as Meeting[], problem: null })
	]);
	// Google was the only calendar, and it failed: the card's error, not a note.
	if (accounts.length === 0 && fromGoogle.problem) throw new Error(fromGoogle.problem);
	const events = [
		...dav.events.filter((e) => e.status?.toUpperCase() !== 'CANCELLED').map(meetingOf),
		...fromGoogle.events
	]
		.filter((e) => Date.parse(e.end) > now && Date.parse(e.start) < end.getTime())
		.sort((a, b) => Date.parse(a.start) - Date.parse(b.start));
	return {
		events,
		problems: [...dav.problems, ...(fromGoogle.problem ? [fromGoogle.problem] : [])]
	};
}

export type MeetingGroup = 'Now' | 'Later today' | 'Tomorrow' | 'Later';

/** Which heading an event sits under, by the user's local day; null once it has ended. */
export function groupOf(m: Meeting, now = new Date()): MeetingGroup | null {
	if (Date.parse(m.end) <= now.getTime()) return null;
	const start = new Date(m.start);
	if (start.getTime() <= now.getTime()) return 'Now';
	const day = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
	const days = Math.round((day(start) - day(now)) / 86_400_000);
	if (days <= 0) return 'Later today';
	return days === 1 ? 'Tomorrow' : 'Later';
}

const ORDER: MeetingGroup[] = ['Now', 'Later today', 'Tomorrow', 'Later'];

/** The meetings still to come or running, under their headings. */
export function groupMeetings(
	events: Meeting[],
	now = new Date()
): { name: MeetingGroup; events: Meeting[] }[] {
	return ORDER.map((name) => ({
		name,
		events: events.filter((m) => groupOf(m, now) === name)
	})).filter((g) => g.events.length > 0);
}
