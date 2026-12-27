/**
 * Keeps the Chat sidebar and active conversation synchronized across concurrent
 * clients (Desktop WebView + Remote Owner Browser) by reacting to `EventBus`
 * `CoreEvent`s for conversations running in another window.
 */
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import type { DbConversationSummary } from '#lib/stores/db.ts';
import {
	registerCoreEventListener,
	registerResyncListener
} from '#lib/stores/coreEventBridge.svelte.ts';
import { getActiveConversationId, setWorkingDirState } from '#lib/stores/session.svelte.ts';
import { loadConversationMessages, savedConversationIds } from '#lib/stores/chat/conversations.ts';
import {
	getConversations,
	runs,
	setConversations,
	type Conversation
} from '#lib/stores/chat/state.svelte.ts';

let started = false;
let refreshTimer: ReturnType<typeof setTimeout> | null = null;
let refreshing = false;
/** A refresh asked for while one ran: run again after it (with this reload). */
let again: { reloadId?: string } | null = null;

function isChatSessionId(id: string): boolean {
	return (
		id.length > 0 &&
		!id.startsWith('mem-extract-') &&
		!id.startsWith('notebook-') &&
		!id.startsWith('job-') &&
		!id.startsWith('shell-') &&
		!id.startsWith('code-')
	);
}

/**
 * The sidebar list as `summaries` gives it.
 *
 * A conversation already in the list is updated in place and kept, never
 * copied: a running turn holds that object and writes its steps and answer
 * to it. A copy would leave the turn writing to an object nothing shows,
 * and the chat would stop on screen mid-turn.
 *
 * With `expected`, the chats that were saved when the list was asked for, a
 * chat the list leaves out is dropped only when it is one of them. Any other
 * was made here meanwhile, and stays on top.
 */
export function mergeConversationSummaries(
	existing: Conversation[],
	summaries: Pick<DbConversationSummary, 'id' | 'title' | 'created_at' | 'updated_at' | 'unread'>[],
	expected?: ReadonlySet<string>
): Conversation[] {
	const existingById = new Map(existing.map((c) => [c.id, c]));
	const listed = new Set(summaries.map((s) => s.id));
	const made = expected ? existing.filter((c) => !listed.has(c.id) && !expected.has(c.id)) : [];
	const saved = summaries.map((s) => {
		const prev = existingById.get(s.id);
		if (prev) {
			prev.title = s.title;
			prev.updatedAt = s.updated_at;
			prev.unread = s.unread;
			return prev;
		}
		return {
			id: s.id,
			title: s.title,
			messages: [],
			createdAt: s.created_at,
			updatedAt: s.updated_at,
			contextUsage: null,
			searchSteps: [],
			messageSteps: {},
			messageStats: {},
			messageStops: {},
			sourceUrls: [],
			isRestoringSession: false,
			sessionRestoreSkipped: false,
			unread: s.unread
		};
	});
	return [...made, ...saved];
}

/** Each chat's folder as the database last gave it here. */
const seenDirs = new Map<string, string>();

/**
 * Take each chat's folder from the list when it is new here or another
 * client changed it. Without this a chat made elsewhere (a browser, the API,
 * a guest) ran this client's turns, its notice turns too, in the default
 * folder. One that only this client changed keeps its value, even before
 * its database write lands. NULL (a chat older than per-chat folders) is
 * the window's to fill (`initChatStore`).
 */
export function syncWorkingDirs(
	summaries: Pick<DbConversationSummary, 'id' | 'working_dir'>[]
): void {
	for (const s of summaries) {
		if (s.working_dir === null || seenDirs.get(s.id) === s.working_dir) continue;
		seenDirs.set(s.id, s.working_dir);
		setWorkingDirState(s.id, s.working_dir || null);
	}
}

async function refreshConversationList(reloadId?: string): Promise<void> {
	if (refreshing) {
		again = { reloadId: reloadId ?? again?.reloadId };
		return;
	}
	refreshing = true;
	try {
		const expected = savedConversationIds();
		const summaries = await rpc.db_list_conversations();
		setConversations(mergeConversationSummaries(getConversations(), summaries, expected));
		syncWorkingDirs(summaries);
		const activeId = getActiveConversationId();
		// The open chat is kept, not copied (see above), so its messages are
		// read again: a turn another client ran is in the database only.
		if (reloadId && activeId === reloadId && !runs.get(reloadId)?.generating) {
			await loadConversationMessages(reloadId, { fresh: true });
		}
	} catch {
		// Ignore transient fetch errors during background sync.
	} finally {
		refreshing = false;
		const next = again;
		again = null;
		if (next) void refreshConversationList(next.reloadId);
	}
}

/** The chat a pending refresh will read again, kept when a later ask names none. */
let pendingReload: string | undefined;

function scheduleRefresh(reloadId?: string): void {
	if (refreshTimer) clearTimeout(refreshTimer);
	if (reloadId) pendingReload = reloadId;
	refreshTimer = setTimeout(() => {
		refreshTimer = null;
		const id = pendingReload;
		pendingReload = undefined;
		void refreshConversationList(id);
	}, 250);
}

/** The database has messages of this chat that this client hasn't read. */
function markStale(id: string): void {
	const conv = getConversations().find((c) => c.id === id);
	if (conv) conv.stale = true;
}

/** Show the running turns that this page doesn't show yet (`followRunningChats`). */
let followRunning: () => Promise<void> = async () => {};

function handleCoreEvent(event: CoreEvent): void {
	if (event.type === 'turnComplete') {
		if (!isChatSessionId(event.session_id)) return;
		markStale(event.session_id);
		scheduleRefresh(event.session_id);
		return;
	}
	if (event.type === 'toolRoundStart') {
		// Another client's turn, or core's own: its message is saved already.
		if (!runs.get(event.session_id)?.generating) markStale(event.session_id);
		return;
	}
	if (event.type === 'promptRequest' && event.kind === 'request_checkpoint') {
		// Its turn's step limit is asked where the turn shows, and the page that
		// sent it may be gone.
		if (!isChatSessionId(event.session_id) || runs.get(event.session_id)?.generating) return;
		void followRunning();
		return;
	}
	if (event.type === 'tokenDelta' || event.type === 'toolStep') {
		if (!isChatSessionId(event.session_id)) return;
		const known = getConversations().some((c) => c.id === event.session_id);
		if (!known) scheduleRefresh();
	}
}

/** Subscribe once to `CoreEvent`s so Desktop & Remote chats stay in sync live. */
export function startChatLiveSync(follow: () => Promise<void> = async () => {}): void {
	followRunning = follow;
	if (started) return;
	started = true;
	registerCoreEventListener((event) => handleCoreEvent(event));
	// Events were missed, and a turn's end may be among them.
	registerResyncListener(() => {
		for (const conv of getConversations()) conv.stale = true;
		scheduleRefresh(getActiveConversationId() ?? undefined);
		void followRunning();
	});
}
