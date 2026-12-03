/**
 * Keeps the Chat sidebar and active conversation synchronized across concurrent
 * clients (Desktop WebView + Remote Owner Browser) by reacting to `EventBus`
 * `CoreEvent`s for conversations running in another window.
 */
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { rpc } from '#lib/ipc/rpc.ts';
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

async function refreshConversationList(reloadId?: string): Promise<void> {
	if (refreshing) return;
	refreshing = true;
	try {
		const summaries = await rpc.db_list_conversations();
		const existingById = new Map(getConversations().map((c) => [c.id, c]));
		const merged: Conversation[] = summaries.map((s) => {
			const prev = existingById.get(s.id);
			if (prev) {
				return {
					...prev,
					title: s.title,
					updatedAt: s.updated_at,
					unread: s.unread
				};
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
		setConversations(merged);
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
