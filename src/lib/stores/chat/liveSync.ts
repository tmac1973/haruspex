/**
 * Keeps the Chat sidebar and active conversation synchronized across concurrent
 * clients (Desktop WebView + Remote Owner Browser) by reacting to `EventBus`
 * `CoreEvent`s for conversations running in another window.
 */
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import type { DbConversationSummary } from '#lib/stores/db.ts';
import { registerCoreEventListener } from '#lib/stores/coreEventBridge.svelte.ts';
import { getActiveConversationId } from '#lib/stores/session.svelte.ts';
import { loadConversationMessages } from '#lib/stores/chat/conversations.ts';
import {
	getConversations,
	runs,
	setConversations,
	type Conversation
} from '#lib/stores/chat/state.svelte.ts';

let started = false;
let refreshTimer: ReturnType<typeof setTimeout> | null = null;
let refreshing = false;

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
 */
export function mergeConversationSummaries(
	existing: Conversation[],
	summaries: Pick<DbConversationSummary, 'id' | 'title' | 'created_at' | 'updated_at' | 'unread'>[]
): Conversation[] {
	const existingById = new Map(existing.map((c) => [c.id, c]));
	return summaries.map((s) => {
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
}

async function refreshConversationList(reloadId?: string): Promise<void> {
	if (refreshing) return;
	refreshing = true;
	try {
		const summaries = await rpc.db_list_conversations();
		setConversations(mergeConversationSummaries(getConversations(), summaries));
		const activeId = getActiveConversationId();
		if (reloadId && activeId === reloadId && !runs.get(reloadId)?.generating) {
			await loadConversationMessages(reloadId);
		}
	} catch {
		// Ignore transient fetch errors during background sync.
	} finally {
		refreshing = false;
	}
}

function scheduleRefresh(reloadId?: string): void {
	if (refreshTimer) clearTimeout(refreshTimer);
	refreshTimer = setTimeout(() => {
		refreshTimer = null;
		void refreshConversationList(reloadId);
	}, 250);
}

function handleCoreEvent(event: CoreEvent): void {
	if (event.type === 'turnComplete') {
		if (!isChatSessionId(event.session_id)) return;
		scheduleRefresh(event.session_id);
		return;
	}
	if (event.type === 'tokenDelta' || event.type === 'toolStep') {
		if (!isChatSessionId(event.session_id)) return;
		const known = getConversations().some((c) => c.id === event.session_id);
		if (!known) scheduleRefresh();
	}
}

/** Subscribe once to `CoreEvent`s so Desktop & Remote chats stay in sync live. */
export function startChatLiveSync(): void {
	if (started) return;
	started = true;
	registerCoreEventListener((event) => handleCoreEvent(event));
}
