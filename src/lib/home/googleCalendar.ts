/**
 * Upcoming meetings from Google Calendar, read through the Google Workspace
 * card's Calendar MCP server (`calendarmcp.googleapis.com`) by calling its
 * `list_events` directly, with no model (#1605). One call per refresh, on
 * the primary calendar: Google counts every call against the user's own
 * project, so the card doesn't fan out across calendars.
 *
 * `list_events` answers much like the Calendar API's `Events.list`, but with
 * the events under `events` (not `items`), each with `start`/`end` as
 * `dateTime` (with an offset) or `date` (all day), and a recurring event
 * already expanded into its occurrences. A Meet link is `conferenceUrl` and
 * `conferenceData.videoEntryPoint`. It takes local times with no offset, in
 * `timeZone`. Shapes from the live server, December 2026.
 */
import type { McpCallOutcome } from '#lib/ipc/gen/McpCallOutcome.ts';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import { getSettings } from '#lib/stores/settings.ts';
import type { Meeting } from '#lib/home/meetings.ts';
import { callMcpToolDirect } from '#lib/ipc/mcpCall.ts';

/** The catalog id of the Workspace card's Calendar member. */
export const GOOGLE_CALENDAR_ENTRY = 'google-calendar';

/** The meetings card's source id for it, in `MeetingsConfig.accountIds`. */
export const GOOGLE_CALENDAR_SOURCE = 'google-calendar';

/** The Google Calendar MCP server, when one is added and turned on. */
export function googleCalendarServer(): McpServerConfig | null {
	return (
		getSettings().integrations.mcp.servers.find(
			(s) => s.enabled && s.source.kind === 'remote' && s.source.entryId === GOOGLE_CALENDAR_ENTRY
		) ?? null
	);
}

interface When {
	date?: string;
	dateTime?: string;
}

interface ApiEvent {
	id?: string;
	iCalUID?: string;
	status?: string;
	summary?: string;
	description?: string;
	location?: string;
	start?: When;
	end?: When;
	conferenceUrl?: string;
	hangoutLink?: string;
	conferenceData?: {
		videoEntryPoint?: { uri?: string };
		entryPoints?: { entryPointType?: string; uri?: string }[];
	};
	organizer?: { email?: string; displayName?: string };
	attendees?: { email?: string; displayName?: string }[];
}

const pad = (n: number) => String(n).padStart(2, '0');

/** `d` as local time with no offset, the way `list_events` takes it. */
export function localStamp(d: Date): string {
	return (
		`${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}` +
		`T${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
	);
}

/** An all-day `YYYY-MM-DD` as local midnight, the way the CalDAV path reads it. */
function localMidnight(date: string): string | null {
	const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(date);
	if (!m) return null;
	return new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3])).toISOString();
}

function instant(when: When | undefined): string | null {
	if (when?.dateTime) return Number.isNaN(Date.parse(when.dateTime)) ? null : when.dateTime;
	return when?.date ? localMidnight(when.date) : null;
}

/** Google's own call link: Meet's, or a conference add-on's video entry. */
function callLink(e: ApiEvent): string | null {
	const links = [
		e.conferenceUrl,
		e.conferenceData?.videoEntryPoint?.uri,
		e.hangoutLink,
		e.conferenceData?.entryPoints?.find((p) => p.entryPointType === 'video')?.uri
	];
	return links.find((l) => l?.startsWith('https://')) ?? null;
}

/** Text that says something, or null. */
const textOf = (s: string | undefined) => s?.trim() || null;

/** Email addresses, without the rooms and resources that have none. */
const emailsOf = (people: { email?: string }[] | undefined) =>
	(people ?? []).flatMap((p) => (p.email ? [p.email] : []));

/** One event as a meeting, or null for a cancelled one or one with no start. */
export function meetingOfGoogle(
	e: ApiEvent,
	joinUrl: (location: string | null, description: string | null) => string | null
): Meeting | null {
	const start = e.status === 'cancelled' ? null : instant(e.start);
	if (!start) return null;
	const end = instant(e.end);
	const location = textOf(e.location);
	return {
		uid: e.iCalUID ?? e.id ?? `${start}-${e.summary ?? ''}`,
		accountId: GOOGLE_CALENDAR_SOURCE,
		summary: e.summary ?? '',
		start,
		end: end && Date.parse(end) >= Date.parse(start) ? end : start,
		allDay: !e.start?.dateTime,
		location,
		organizer: e.organizer?.email ?? null,
		attendees: emailsOf(e.attendees),
		joinUrl: callLink(e) ?? joinUrl(location, textOf(e.description))
	};
}

/** The tool reply as events: `structuredContent` when there is one, else its text. */
function itemsOf(outcome: McpCallOutcome): ApiEvent[] {
	if (outcome.type !== 'complete') throw new Error('Google Calendar asked for input.');
	const text = Array.isArray(outcome.content)
		? (outcome.content as { type?: string; text?: string }[])
				.filter((c) => c.type === 'text' && typeof c.text === 'string')
				.map((c) => c.text)
				.join('')
		: '';
	if (outcome.isError) throw new Error(text || 'Google Calendar returned an error.');
	const reply = (outcome.structuredContent ?? (text ? JSON.parse(text) : {})) as {
		events?: ApiEvent[];
		items?: ApiEvent[];
	};
	// `events` is what the server sends; `items`, the REST API's name, just in case.
	const events = reply.events ?? reply.items;
	return Array.isArray(events) ? events : [];
}

/** The primary calendar's events between `from` and `to`. */
export async function fetchGoogleMeetings(
	server: McpServerConfig,
	from: Date,
	to: Date,
	timeZone: string,
	joinUrl: (location: string | null, description: string | null) => string | null
): Promise<Meeting[]> {
	const outcome = await callMcpToolDirect(server.id, 'list_events', {
		startTime: localStamp(from),
		endTime: localStamp(to),
		timeZone,
		orderBy: 'startTime',
		pageSize: 250
	});
	return itemsOf(outcome).flatMap((e) => meetingOfGoogle(e, joinUrl) ?? []);
}
