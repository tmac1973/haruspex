/**
 * Detach / re-attach plumbing for shell tabs (plan Phase 3).
 *
 * A detached shell lives in its own OS window. The PTY itself never moves —
 * it's owned by Rust and shared across windows; "detach" just changes which
 * webview renders it. The chat thread can't cross JS contexts, so it's handed
 * off through a Rust stash (shell_stash_chat / shell_take_chat); the terminal
 * scrollback is replayed from a Rust ring (shell_get_scrollback).
 */

import { invoke } from '@tauri-apps/api/core';
import { emit, listen, type UnlistenFn } from '@tauri-apps/api/event';
import { openAppWindow } from '#lib/appWindow.ts';

import {
	detachShellSession,
	reattachShellSession,
	type ShellSession
} from '#lib/stores/shell.svelte.ts';
import { getSettings } from '#lib/stores/settings.ts';

/** Target width for the terminal half of a freshly detached window. */
const DETACHED_TERMINAL_TARGET = 760;

/** Event a detached window emits to hand its shell back to the main window. */
const REATTACH_EVENT = 'shell://reattach';

interface ReattachPayload {
	ptyId: number;
	name?: string;
	/** The assistant's mode in the window handing it back. */
	fullAccess?: boolean;
}

/**
 * The detached-shell route for a PTY. The assistant's mode and the tab's name
 * go along in the query, so a Full-access shell stays Full access in its own
 * window, and a tab comes back with the name it left with.
 */
export function detachedShellUrl(ptyId: number, fullAccess: boolean, name?: string): string {
	const query = new URLSearchParams();
	if (fullAccess) query.set('access', 'full');
	if (name) query.set('name', name);
	const q = query.toString();
	return `/shell/${ptyId}${q ? `?${q}` : ''}`;
}

/** The mode a detached-shell URL carries (see `detachedShellUrl`). */
export function fullAccessFromUrl(url: {
	searchParams: { get(name: string): string | null };
}): boolean {
	return url.searchParams.get('access') === 'full';
}

/** The tab name a detached-shell URL carries, else "Shell". */
export function shellNameFromUrl(url: {
	searchParams: { get(name: string): string | null };
}): string {
	return url.searchParams.get('name')?.trim() || 'Shell';
}

/**
 * Pop a shell tab out into its own window. Stashes the chat, opens a window
 * pointed at the detached-shell route, then drops the tab from this window's
 * registry (without killing the PTY — the new window adopts it).
 */
export async function openDetachedShell(session: ShellSession): Promise<void> {
	const ptyId = session.boundSessionId;
	if (ptyId == null) return; // terminal not ready yet — nothing to detach

	await stashHandoff(ptyId, session.serializeChat(), session.serializeTerminal());

	// Size the window so the terminal gets a comfortable width alongside the
	// (saved) sidebar width — otherwise a wide sidebar swamps a fixed-width
	// window and the user has to resize on every detach.
	const sidebarWidth = Math.round(getSettings().shellSidebarWidth);
	try {
		await openAppWindow({
			label: `shell-${ptyId}`,
			url: detachedShellUrl(ptyId, session.fullAccess, session.name),
			title: session.name,
			width: DETACHED_TERMINAL_TARGET + sidebarWidth,
			height: 700
		});
	} catch (e) {
		// The tab stays here: dropping it with no window to take it would lose it.
		console.error('detached shell window error', e);
		return;
	}

	detachShellSession(session.id);
}

/**
 * From inside a detached window: hand the shell back to the main window and
 * close. The PTY survives (Terminal no longer kills on unmount); the main
 * window's listener re-attaches and re-hydrates the stashed chat + scrollback.
 */
export async function handBackToMain(
	ptyId: number,
	chatJson: string,
	name: string,
	scrollback: string,
	fullAccess: boolean
): Promise<void> {
	await stashHandoff(ptyId, chatJson, scrollback);
	await emit(REATTACH_EVENT, { ptyId, name, fullAccess } satisfies ReattachPayload);
}

/** Stash the chat thread + serialized terminal grid for the adopting window. */
async function stashHandoff(ptyId: number, chatJson: string, scrollback: string): Promise<void> {
	await invoke('shell_stash_chat', { sessionId: ptyId, chat: chatJson }).catch((e) =>
		console.error('shell_stash_chat failed', e)
	);
	await invoke('shell_stash_scrollback', { sessionId: ptyId, data: scrollback }).catch((e) =>
		console.error('shell_stash_scrollback failed', e)
	);
}

/**
 * Main-window-only: listen for detached windows handing shells back and
 * re-attach them into the tab strip. Returns an unlisten fn.
 */
export function listenForReattach(): Promise<UnlistenFn> {
	return listen<ReattachPayload>(REATTACH_EVENT, (event) => {
		const { ptyId, name, fullAccess } = event.payload;
		reattachShellSession(ptyId, name, fullAccess ?? null);
	});
}
