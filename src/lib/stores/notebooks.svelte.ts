/**
 * The Notebooks tab's state: the notebook list, the open notebook and the
 * Trash view, over `#lib/notebooks/api.ts`. Every change is written first
 * and the affected notebook re-read, so the screen shows what's stored.
 *
 * Anything that changes a notebook from elsewhere (agent tools, "Save to
 * notebook") calls `emitNotebookChanged`, which refreshes an open notebook
 * and the list.
 */
import * as api from '#lib/notebooks/api.ts';
import type {
	CardKind,
	NewCard,
	NotebookCard,
	NotebookDetail,
	NotebookSource,
	NotebookSummary,
	NotebookTrash,
	RowOp
} from '#lib/notebooks/api.ts';
import { logDebug } from '#lib/debugLog.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import {
	registerCoreEventListener,
	registerResyncListener
} from '#lib/stores/coreEventBridge.svelte.ts';
import { forwardToMain, listenForNotebookChanges } from '#lib/notebooks/windowSync.ts';
import { localBackend, onlyThere, type NotebookBackend } from '#lib/notebooks/backend.svelte.ts';
import { countTags, type TagCount } from '#lib/notebooks/tags.ts';
import type { EngineClient } from '#lib/engine/client.svelte.ts';
import {
	checkLinks,
	collectAllLinks,
	linkStatuses,
	shouldAutoCheck,
	type LinkStatus
} from '#lib/notebooks/links.ts';
import { errMessage } from '#lib/utils/error.ts';

let list = $state<NotebookSummary[]>([]);
let listLoaded = $state(false);
let open = $state<NotebookDetail | null>(null);
let openId = $state<string | null>(null);
/** A card to scroll to and flash once it renders. */
let focusCard = $state<{ id: string; rowId?: string; at: number } | null>(null);
let showTrash = $state(false);
let trash = $state<NotebookTrash>({ notebooks: [], cards: [] });
let tagFilter = $state<string | null>(null);
/** Where the open notebook lives: here, or a paired computer. */
let backend = $state.raw<NotebookBackend>(localBackend);
let stopPeerWatch: (() => void) | null = null;
/** The open notebook's link-check verdicts, by URL. */
let links = $state<Record<string, LinkStatus>>({});
let checkingLinks = $state(false);

export function getNotebookList(): NotebookSummary[] {
	return list;
}
export function isNotebookListLoaded(): boolean {
	return listLoaded;
}
export function getOpenNotebook(): NotebookDetail | null {
	return open;
}
export function getOpenNotebookId(): string | null {
	return openId;
}
export function getFocusCard(): { id: string; rowId?: string; at: number } | null {
	return focusCard;
}
export function isTrashShown(): boolean {
	return showTrash;
}
export function getTrash(): NotebookTrash {
	return trash;
}
export function getTagFilter(): string | null {
	return tagFilter;
}
export function getOpenBackend(): NotebookBackend {
	return backend;
}
export function getLinkStatus(url: string): LinkStatus | undefined {
	return links[url];
}
export function getLinkStatuses(): Record<string, LinkStatus> {
	return links;
}
export function isCheckingLinks(): boolean {
	return checkingLinks;
}

/** Check the open notebook's links now (this computer's notebooks only). */
export async function checkOpenLinks(quiet = false): Promise<void> {
	if (!open || backend.kind !== 'local' || checkingLinks) return;
	const id = open.notebook.id;
	checkingLinks = true;
	try {
		const urls = await collectAllLinks(open.cards, backend.rows);
		if (openId !== id) return;
		if (urls.length === 0) {
			if (!quiet) showToast('This notebook has no web links.', { kind: 'info' });
			return;
		}
		const found = await checkLinks(id, urls);
		if (openId !== id) return;
		links = Object.fromEntries(found.map((l) => [l.url, l]));
		const broken = found.filter((l) => l.state === 'broken').length;
		if (!quiet || broken) {
			showToast(
				broken ? `${broken} broken ${broken === 1 ? 'link' : 'links'}.` : 'Every link works.',
				{ kind: broken ? 'info' : 'success' }
			);
		}
	} catch (e) {
		if (!quiet) fail('Checking links', e);
		else logDebug('notebooks', 'link check failed', { error: errMessage(e) });
	} finally {
		checkingLinks = false;
	}
}

/** Read the last verdicts, and check again when a week has passed. */
async function linksOnOpen(nb: NotebookDetail): Promise<void> {
	links = {};
	if (backend.kind !== 'local') return;
	try {
		const kept = await linkStatuses(nb.notebook.id);
		if (openId === nb.notebook.id) links = Object.fromEntries(kept.map((l) => [l.url, l]));
	} catch (e) {
		logDebug('notebooks', 'reading link status failed', { error: errMessage(e) });
	}
	// Checking a notebook with no links does nothing.
	if (openId === nb.notebook.id && shouldAutoCheck(nb.notebook)) {
		void checkOpenLinks(true).catch((e) =>
			logDebug('notebooks', 'link check failed', { error: errMessage(e) })
		);
	}
}

/** Refuse what only the computer the open notebook is on can do. */
function here(able: boolean): boolean {
	if (able) return true;
	showToast(onlyThere(backend.peerName).message, { kind: 'info' });
	return false;
}

export function setTagFilter(tag: string | null): void {
	tagFilter = tag;
}

/** Every tag in use once, with how many notebooks have it: most used first. */
export const tagCounts = (): TagCount[] => countTags(list.map((n) => n.tags));

function fail(what: string, e: unknown): void {
	logDebug('notebooks', `${what} failed`, { error: errMessage(e) });
	showToast(`${what} failed: ${errMessage(e)}`, { kind: 'error' });
}

export async function loadNotebookList(): Promise<void> {
	try {
		list = await api.listNotebooks();
		listLoaded = true;
	} catch (e) {
		fail('Loading notebooks', e);
	}
}

async function reloadOpen(): Promise<void> {
	if (!openId) return;
	const seq = openSeq;
	const id = openId;
	const overtaken = () => seq !== openSeq || id !== openId;
	try {
		const read = await backend.get(id);
		if (!overtaken()) open = read;
	} catch (e) {
		if (overtaken()) return;
		// Deleted elsewhere: close it.
		logDebug('notebooks', 'open notebook is gone', { error: errMessage(e) });
		open = null;
		openId = null;
	}
}

/** Read everything again after a restore replaced notebooks underneath. */
export async function reloadAllNotebooks(): Promise<void> {
	await loadNotebookList();
	if (backend === localBackend) await reloadOpen();
	if (showTrash) await loadTrash();
}

/** Open a notebook, and optionally bring one of its cards (and row) into view. */
export async function openNotebook(id: string, cardId?: string, rowId?: string): Promise<boolean> {
	return openNotebookOn(localBackend, id, cardId, rowId);
}

/** Counts opens, so one that a later open overtook drops its result. */
let openSeq = 0;

/**
 * Open a notebook on `be` (this computer, or a paired one). A paired
 * computer's changes reach the open notebook through its events. False when
 * it could not be read, or when another open came after it.
 */
export async function openNotebookOn(
	be: NotebookBackend,
	id: string,
	cardId?: string,
	rowId?: string,
	client?: EngineClient
): Promise<boolean> {
	showTrash = false;
	stopPeerWatch?.();
	stopPeerWatch = null;
	backend = be;
	if (client) {
		stopPeerWatch = client.onNotebookChanged((changed) => {
			if (changed === openId && backend === be) void reloadOpen();
		});
	}
	openId = id;
	const seq = ++openSeq;
	try {
		const read = await be.get(id);
		if (seq !== openSeq) return false;
		open = read;
		void linksOnOpen(open);
	} catch (e) {
		if (seq !== openSeq) return false;
		logDebug('notebooks', 'open failed', { error: errMessage(e) });
		closeNotebook();
		showToast('That notebook was deleted.', { kind: 'error' });
		return false;
	}
	focusCard = cardId ? { id: cardId, rowId, at: Date.now() } : null;
	if (!listLoaded) void loadNotebookList();
	return true;
}

export function closeNotebook(): void {
	open = null;
	openId = null;
	stopPeerWatch?.();
	stopPeerWatch = null;
	backend = localBackend;
}

export async function newNotebook(title: string, tags: string[] = []): Promise<string | null> {
	try {
		const nb = await api.createNotebook(title, tags);
		await loadNotebookList();
		await openNotebook(nb.id);
		return nb.id;
	} catch (e) {
		fail('Creating the notebook', e);
		return null;
	}
}

export async function patchNotebook(
	id: string,
	patch: { title?: string; pinned?: boolean; tags?: string[] }
): Promise<void> {
	if (id === openId && !here(backend.can.arrange)) return;
	try {
		await api.updateNotebook(id, patch);
		await loadNotebookList();
		if (id === openId) await reloadOpen();
	} catch (e) {
		fail('Saving the notebook', e);
	}
}

export async function trashNotebook(id: string): Promise<void> {
	if (id === openId && !here(backend.can.trash)) return;
	try {
		await api.deleteNotebook(id);
		if (id === openId) closeNotebook();
		await loadNotebookList();
		showToast('Moved to Trash.', {
			actionLabel: 'Undo',
			onAction: () => void restoreNotebookFromTrash(id)
		});
	} catch (e) {
		fail('Deleting the notebook', e);
	}
}

export async function restoreNotebookFromTrash(id: string): Promise<void> {
	try {
		await api.restoreNotebook(id);
		await Promise.all([loadNotebookList(), showTrash ? loadTrash() : Promise.resolve()]);
	} catch (e) {
		fail('Restoring the notebook', e);
	}
}

export async function purgeNotebookForGood(id: string): Promise<void> {
	try {
		await api.purgeNotebook(id);
		await loadTrash();
	} catch (e) {
		fail('Deleting the notebook', e);
	}
}

/** Add a card after `afterCardId` (at the end when null) and focus it. */
export async function addCard(
	card: NewCard,
	afterCardId: string | null = null,
	source: NotebookSource = api.USER_SOURCE
): Promise<NotebookCard | null> {
	if (!openId) return null;
	try {
		const added = await backend.addCard(openId, card, source, afterCardId);
		await reloadOpen();
		focusCard = { id: added.id, at: Date.now() };
		void loadNotebookList();
		return added;
	} catch (e) {
		fail('Adding the card', e);
		return null;
	}
}

/** Replace a card in the open notebook with what the database returned. */
function replaceCard(card: NotebookCard): void {
	if (!open) return;
	open = { ...open, cards: open.cards.map((c) => (c.id === card.id ? card : c)) };
}

/**
 * Run a write against one card. On a version conflict the card is reloaded
 * and the user told; the caller gets `null` and keeps its unsaved input.
 */
async function writeCard(
	what: string,
	run: () => Promise<NotebookCard>
): Promise<NotebookCard | null> {
	try {
		const card = await run();
		replaceCard(card);
		return card;
	} catch (e) {
		if (api.isConflict(e)) {
			await reloadOpen();
			showToast('This card changed elsewhere — reloaded.', { kind: 'info' });
		} else {
			fail(what, e);
		}
		return null;
	}
}

export function saveCard(
	card: NotebookCard,
	patch: { title?: string; body?: string; meta?: string },
	source: NotebookSource = api.USER_SOURCE
): Promise<NotebookCard | null> {
	return writeCard('Saving the card', () => backend.updateCard(card, patch, source));
}

export function applyRows(
	card: NotebookCard,
	ops: RowOp[],
	source: NotebookSource = api.USER_SOURCE
): Promise<NotebookCard | null> {
	return writeCard('Saving the table', () => backend.applyRows(card, ops, source));
}

export function setColumns(
	card: NotebookCard,
	columns: unknown[],
	source: NotebookSource = api.USER_SOURCE
): Promise<NotebookCard | null> {
	if (!here(backend.can.arrange)) return Promise.resolve(null);
	return writeCard('Saving the columns', () =>
		api.setColumns(card.id, card.version, columns, source)
	);
}

/** All of a table's rows from `offset`, wherever the open notebook is. */
export function loadRows(
	cardId: string,
	offset: number,
	limit: number
): Promise<api.NotebookRow[]> {
	return backend.rows(cardId, offset, limit);
}

/** Put a card back as revision `revisionId` had it. */
export async function restoreRevision(cardId: string, revisionId: number): Promise<boolean> {
	try {
		const card = await backend.rollback(cardId, revisionId, api.USER_SOURCE);
		replaceCard(card);
		return true;
	} catch (e) {
		fail('Restoring that version', e);
		return false;
	}
}

/** Put a card right after `afterCardId`, or first when null. */
export async function moveCard(cardId: string, afterCardId: string | null): Promise<void> {
	if (!here(backend.can.arrange)) return;
	try {
		await api.moveCard(cardId, afterCardId);
		await reloadOpen();
	} catch (e) {
		fail('Moving the card', e);
	}
}

/** Move a card up or down one place. */
export async function nudgeCard(cardId: string, delta: -1 | 1): Promise<void> {
	if (!open) return;
	const ids = open.cards.map((c) => c.id);
	const i = ids.indexOf(cardId);
	const j = i + delta;
	if (i < 0 || j < 0 || j >= ids.length) return;
	// Up: after the card two above (or first). Down: after the next card.
	const after = delta === 1 ? ids[j] : j === 0 ? null : ids[j - 1];
	await moveCard(cardId, after);
}

export async function trashCard(cardId: string): Promise<void> {
	try {
		await backend.deleteCard(cardId);
		await reloadOpen();
		showToast(
			'Card moved to Trash.',
			backend.can.trash
				? { actionLabel: 'Undo', onAction: () => void restoreCardFromTrash(cardId) }
				: {}
		);
	} catch (e) {
		fail('Deleting the card', e);
	}
}

export async function restoreCardFromTrash(cardId: string): Promise<void> {
	try {
		await api.restoreCard(cardId);
		await Promise.all([reloadOpen(), showTrash ? loadTrash() : Promise.resolve()]);
	} catch (e) {
		fail('Restoring the card', e);
	}
}

export async function purgeCardForGood(cardId: string): Promise<void> {
	try {
		await api.purgeCard(cardId);
		await loadTrash();
	} catch (e) {
		fail('Deleting the card', e);
	}
}

export async function loadTrash(): Promise<void> {
	try {
		trash = await api.trashList();
	} catch (e) {
		fail('Loading Trash', e);
	}
}

export async function openTrash(): Promise<void> {
	showTrash = true;
	closeNotebook();
	await loadTrash();
}

export function closeTrash(): void {
	showTrash = false;
}

/** A default card of `kind`, as "Add card" makes it. */
export function blankCard(kind: CardKind): NewCard {
	return { kind, title: '', body: '', meta: '{}', rows: null };
}

type ChangeListener = (notebookId: string, cardIds: string[]) => void;
let listeners: ChangeListener[] = [];

/** Listen for notebook changes made anywhere in the app. */
export function onNotebookChanged(fn: ChangeListener): () => void {
	listeners = [...listeners, fn];
	return () => {
		listeners = listeners.filter((l) => l !== fn);
	};
}

/**
 * Say a notebook changed outside the Notebooks tab's own controls: the
 * open notebook and the list refresh, and listeners hear of it. In a
 * detached Shell or Code window, the main window hears of it too.
 */
export function emitNotebookChanged(notebookId: string, cardIds: string[] = []): void {
	noteChangeHere(notebookId, cardIds);
	forwardToMain({ notebookId, cardIds });
}

/**
 * Main window and browser: refresh when core changes a notebook (a turn's
 * notebook tools, or a job saving its run). Returns the function that stops.
 */
export function watchCoreNotebookChanges(): () => void {
	const stops = [
		registerCoreEventListener((event) => {
			if (event.type === 'notebookChanged') noteChangeHere(event.notebook_id, event.card_ids);
		}),
		// Events were missed: a change may have been one of them.
		registerResyncListener(() => {
			if (listLoaded) void reloadAllNotebooks();
		})
	];
	return () => stops.forEach((stop) => stop());
}

/** Main window: refresh when another window changes a notebook. */
export async function listenForOtherWindowsNotebookChanges(): Promise<() => void> {
	return listenForNotebookChanges((c) => noteChangeHere(c.notebookId, c.cardIds)).catch(
		() => () => {}
	);
}

function noteChangeHere(notebookId: string, cardIds: string[]): void {
	if (notebookId === openId && backend.kind === 'local') void reloadOpen();
	if (listLoaded) void loadNotebookList();
	for (const fn of listeners) {
		try {
			fn(notebookId, cardIds);
		} catch (e) {
			logDebug('notebooks', 'change listener failed', { error: errMessage(e) });
		}
	}
}
