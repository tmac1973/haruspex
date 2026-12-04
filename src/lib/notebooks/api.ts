/**
 * Typed calls to the notebook commands (`src-tauri/src/db/notebook_*.rs`).
 * They throw on failure; a stale `expectedVersion` throws `'conflict'`
 * (see `isConflict`), which callers answer by re-reading the card.
 */
import { invoke } from '@tauri-apps/api/core';
import { callRpc } from '#lib/ipc/transport.ts';
import type { NotebookSummary } from '#lib/ipc/gen/NotebookSummary.ts';
import type { NotebookDetail } from '#lib/ipc/gen/NotebookDetail.ts';
import type { NotebookCard } from '#lib/ipc/gen/NotebookCard.ts';
import type { NotebookRow } from '#lib/ipc/gen/NotebookRow.ts';
import type { NewCard } from '#lib/ipc/gen/NewCard.ts';
import type { RowOp } from '#lib/ipc/gen/RowOp.ts';
import type { CardHistoryEntry } from '#lib/ipc/gen/CardHistoryEntry.ts';
import type { CardSnapshot } from '#lib/ipc/gen/CardSnapshot.ts';
import type { NotebookSearchHit } from '#lib/ipc/gen/NotebookSearchHit.ts';
import type { NotebookTrash } from '#lib/ipc/gen/NotebookTrash.ts';
import type { NotebookFile } from '#lib/ipc/gen/NotebookFile.ts';
import { errMessage } from '#lib/utils/error.ts';
import { mediaUrls } from '#lib/utils/mediaUrl.ts';

export type {
	NotebookSummary,
	NotebookDetail,
	NotebookCard,
	NotebookRow,
	NewCard,
	RowOp,
	CardHistoryEntry,
	CardSnapshot,
	NotebookSearchHit,
	NotebookTrash,
	NotebookFile
};

export type CardKind = 'text' | 'table' | 'checklist' | 'python' | 'attachment' | 'image' | 'chart';

/** Who changed a card: stored as JSON on the card and on each revision. */
export interface NotebookSource {
	kind: 'user' | 'chat' | 'notebook_chat' | 'shell' | 'code' | 'job' | 'python' | 'import';
	/** The conversation, Code session or job behind it, for the link back. */
	ref?: string;
	/** Its title when the change was made. */
	label?: string;
}

export const USER_SOURCE: NotebookSource = { kind: 'user' };

/** Whether an error is the version check failing. */
export function isConflict(e: unknown): boolean {
	return errMessage(e) === 'conflict';
}

export function parseSource(json: string): NotebookSource {
	try {
		const v = JSON.parse(json) as NotebookSource;
		return v && typeof v.kind === 'string' ? v : USER_SOURCE;
	} catch {
		return USER_SOURCE;
	}
}

export function parseMeta<T = Record<string, unknown>>(json: string): T {
	try {
		const v = JSON.parse(json) as unknown;
		return (v && typeof v === 'object' ? v : {}) as T;
	} catch {
		return {} as T;
	}
}

const src = (s: NotebookSource) => JSON.stringify(s);

export function listNotebooks(includeDeleted = false): Promise<NotebookSummary[]> {
	return callRpc<NotebookSummary[]>('notebook_list', { includeDeleted });
}

export function getNotebook(id: string): Promise<NotebookDetail> {
	return callRpc<NotebookDetail>('notebook_get', { id });
}

export function createNotebook(title: string, tags: string[] = []): Promise<NotebookSummary> {
	return callRpc<NotebookSummary>('notebook_create', { title, tags });
}

export function updateNotebook(
	id: string,
	patch: { title?: string; pinned?: boolean; tags?: string[] }
): Promise<NotebookSummary> {
	return callRpc<NotebookSummary>('notebook_update', {
		id,
		title: patch.title ?? null,
		pinned: patch.pinned ?? null,
		tags: patch.tags ?? null
	});
}

export function deleteNotebook(id: string): Promise<void> {
	return callRpc<void>('notebook_delete', { id });
}

export function restoreNotebook(id: string): Promise<void> {
	return callRpc<void>('notebook_restore', { id });
}

export function purgeNotebook(id: string): Promise<void> {
	return callRpc<void>('notebook_purge', { id });
}

export function getCard(cardId: string): Promise<NotebookCard> {
	return callRpc<NotebookCard>('notebook_card_get', { cardId });
}

export function addCard(
	notebookId: string,
	card: NewCard,
	source: NotebookSource,
	afterCardId: string | null = null
): Promise<NotebookCard> {
	return callRpc<NotebookCard>('notebook_card_add', {
		notebookId,
		afterCardId,
		card,
		source: src(source)
	});
}

export function updateCard(
	cardId: string,
	expectedVersion: number,
	patch: { title?: string; body?: string; meta?: string },
	source: NotebookSource
): Promise<NotebookCard> {
	return callRpc<NotebookCard>('notebook_card_update', {
		cardId,
		expectedVersion,
		title: patch.title ?? null,
		body: patch.body ?? null,
		meta: patch.meta ?? null,
		source: src(source)
	});
}

/** Put a card right after `afterCardId`, or first when null. */
export function moveCard(cardId: string, afterCardId: string | null): Promise<void> {
	return callRpc<void>('notebook_card_move', { cardId, afterCardId });
}

export function deleteCard(cardId: string): Promise<void> {
	return callRpc<void>('notebook_card_delete', { cardId });
}

export function restoreCard(cardId: string): Promise<void> {
	return callRpc<void>('notebook_card_restore', { cardId });
}

export function purgeCard(cardId: string): Promise<void> {
	return callRpc<void>('notebook_card_purge', { cardId });
}

export function getRows(cardId: string, offset: number, limit: number): Promise<NotebookRow[]> {
	return callRpc<NotebookRow[]>('notebook_rows_get', { cardId, offset, limit });
}

export function applyRows(
	cardId: string,
	expectedVersion: number,
	ops: RowOp[],
	source: NotebookSource
): Promise<NotebookCard> {
	return callRpc<NotebookCard>('notebook_rows_apply', {
		cardId,
		expectedVersion,
		ops,
		source: src(source)
	});
}

export function setColumns(
	cardId: string,
	expectedVersion: number,
	columns: unknown[],
	source: NotebookSource
): Promise<NotebookCard> {
	return callRpc<NotebookCard>('notebook_columns_set', {
		cardId,
		expectedVersion,
		columns: JSON.stringify(columns),
		source: src(source)
	});
}

export function cardHistory(cardId: string): Promise<CardHistoryEntry[]> {
	return callRpc<CardHistoryEntry[]>('notebook_card_history', { cardId });
}

export function cardRevision(revisionId: number): Promise<CardSnapshot> {
	return callRpc<CardSnapshot>('notebook_card_revision', { revisionId });
}

export function rollbackCard(
	cardId: string,
	revisionId: number,
	source: NotebookSource
): Promise<NotebookCard> {
	return callRpc<NotebookCard>('notebook_card_rollback', {
		cardId,
		revisionId,
		source: src(source)
	});
}

export function searchKeyword(query: string, limit = 50): Promise<NotebookSearchHit[]> {
	return callRpc<NotebookSearchHit[]>('notebook_search_keyword', { query, limit });
}

/** Search notebooks: keyword hits, merged with meaning-based ones when `semantic`. */
export function search(query: string, semantic: boolean, limit = 50): Promise<NotebookSearchHit[]> {
	return callRpc<NotebookSearchHit[]>('notebook_search', { query, limit, semantic });
}

export interface SemanticStatus {
	model_present: boolean;
	pending: number;
}

export function semanticStatus(): Promise<SemanticStatus> {
	return callRpc<SemanticStatus>('notebook_semantic_status');
}

/** Embed up to `limit` changed cards; how many still wait. */
export function embedPending(limit = 16): Promise<number> {
	return callRpc<number>('notebook_embed_pending', { limit });
}

export function trashList(): Promise<NotebookTrash> {
	return callRpc<NotebookTrash>('notebook_trash_list');
}

/** Keep a copy of a file the user picked or dropped. */
export function storeFilePath(path: string): Promise<NotebookFile> {
	return invoke<NotebookFile>('notebook_file_store_path', { path });
}

/** Keep a file an agent names: in its working folder, or a full path in Shell. */
export function storeFileForAgent(workdir: string | null, path: string): Promise<NotebookFile> {
	return invoke<NotebookFile>('notebook_file_store_agent', { workdir, path });
}

/** Keep bytes made in the app (a pasted picture, a plot). */
export function storeFileBytes(
	bytes: Uint8Array,
	name: string,
	mime: string
): Promise<NotebookFile> {
	return invoke<NotebookFile>('notebook_file_store', bytes, {
		headers: { 'x-name': encodeURIComponent(name), 'x-mime': encodeURIComponent(mime) }
	});
}

export function filePath(hash: string): Promise<string> {
	return invoke<string>('notebook_file_path', { hash });
}

/** Open a kept file with the app the system uses for its type. */
export function openFile(hash: string, name: string): Promise<void> {
	return invoke<void>('notebook_file_open', { hash, name });
}

/** Keep a picture from the image cache as a notebook file. */
export function fileFromImage(hash: string): Promise<NotebookFile> {
	return invoke<NotebookFile>('notebook_file_from_image', { hash });
}

export function saveFileAs(hash: string, path: string): Promise<void> {
	return invoke<void>('notebook_file_save_as', { hash, path });
}

/**
 * Notebook files by hash. The web client reads them from the owner server's
 * `/api/v1/image/` route, which falls back to notebook files (Settings → Remote
 * control).
 */
const fileUrls = mediaUrls('haruspex-notebook-file', '/api/v1/image/');

/** The URL a notebook file is shown from, or '' for a malformed hash. */
export function fileUrl(hash: string): string {
	return fileUrls.src(hash) ?? '';
}
