<script lang="ts">
	/**
	 * Saved Code sessions, newest first, each with its folder and when it was
	 * last active. A folder with several sessions holds them under one row.
	 * Click opens a session as a sub-tab (or brings forward the window that has
	 * it); right-click (or double-click to rename) renames or deletes it. A fork shows a branch glyph, and
	 * a session open in a window of its own a small window mark, kept current
	 * from Rust's claim announcements (`code://claims`) rather than polled.
	 * Select turns on a checkbox per row, shift-click for a range, to delete
	 * many at once, here and on other computers (`RowSelection`, as Chat's).
	 */
	import { isTauriRuntime } from '#lib/ipc/transport.ts';
	import { startDragResize } from '#lib/utils/dragResize.ts';
	import { isNarrowScreen } from '#lib/utils/narrowScreen.ts';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import { listCodeSessions, updateCodeSessionMeta } from '#lib/code/db.ts';
	import type { CodeSessionSummary } from '#lib/code/db.ts';
	import {
		folderName,
		forkedFromTitle,
		isUnsetTitle,
		lastActive,
		locationLabel,
		sessionLabel,
		sidebarEntries
	} from '#lib/code/sessionList.ts';
	import BranchGlyph from '#lib/components/code/BranchGlyph.svelte';
	import PeerSessionSection, {
		peerSessionsShown
	} from '#lib/components/code/PeerSessionSection.svelte';
	import SelectFooter from '#lib/components/SelectFooter.svelte';
	import { peerViews, showsCodeSection } from '#lib/peers/store.svelte.ts';
	import { deleteRemoteSession } from '#lib/peers/remoteCodeSession.svelte.ts';
	import { RowSelection, rowKey } from '#lib/stores/rowSelection.svelte.ts';
	import { titleMatches } from '#lib/chat/search.ts';
	import { onClaimsChanged, openSessionIds } from '#lib/code/claims.ts';
	import { registerCoreEventListener } from '#lib/stores/coreEventBridge.svelte.ts';
	import { worktreeOffer, worktreeOutcome } from '#lib/code/folders.ts';
	import {
		deleteSession,
		getActiveSessionId,
		getOpenSessions,
		getOpenViews,
		openSession
	} from '#lib/stores/code.svelte.ts';
	import { getSettings, updateSettings } from '#lib/stores/settings.ts';
	import { showToast } from '#lib/stores/toasts.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';
	import { tick } from 'svelte';
	import { openFile, openFolder } from '#lib/editor/openFiles.ts';
	import { rowMenu } from '#lib/actions/rowMenu.ts';
	import type { RowMenuItem } from '#lib/stores/rowMenu.svelte.ts';

	let { onNew }: { onNew: () => void } = $props();

	let list = $state<CodeSessionSummary[]>([]);
	let loadError = $state<string | null>(null);
	/** Titles and folders with every word typed; empty shows them all. */
	let filter = $state('');
	const entries = $derived(
		sidebarEntries(
			filter.trim()
				? list.filter((s) => titleMatches(`${sessionLabel(s)} ${locationLabel(s)}`, filter))
				: list
		)
	);
	const activeId = $derived(getActiveSessionId());
	const openIds = $derived(new Set(getOpenViews().map((s) => s.id)));
	/** Sessions some window has open, this one included (Rust's claims). */
	let claimedIds = $state<string[]>([]);
	/** Open in another window: claimed, but not a sub-tab here. */
	const elsewhereIds = $derived(new Set(claimedIds.filter((id) => !openIds.has(id))));

	async function refreshClaims(): Promise<void> {
		claimedIds = await openSessionIds();
	}

	$effect(() => {
		let stop: (() => void) | null = null;
		let gone = false;
		void refreshClaims();
		// A session deleted in its own window leaves the list too.
		void onClaimsChanged(() => {
			void refreshClaims();
			void refresh();
		}).then((f) => {
			if (gone) f();
			else stop = f;
		});
		return () => {
			gone = true;
			stop?.();
		};
	});
	// Core named a session, maybe one no page has open.
	$effect(() =>
		registerCoreEventListener((event) => {
			if (event.type === 'codeSessionRenamed') void refresh();
		})
	);
	let collapsedRoots = $state<Record<string, boolean>>({});

	// A phone has no room for it beside a session: it starts closed there, opens
	// over the session, and what is kept is the wide window's choice.
	let open = $state(getSettings().codeSidebarOpen && !isNarrowScreen());
	const MIN_WIDTH = 180;
	const MAX_WIDTH = 640;
	let width = $state(Math.max(MIN_WIDTH, Math.min(MAX_WIDTH, getSettings().codeSidebarWidth)));

	export async function refresh(): Promise<void> {
		try {
			list = await listCodeSessions();
			loadError = null;
		} catch (e) {
			loadError = errMessage(e);
		}
	}

	// Reload when an open session is created, renamed, or finishes a turn
	// (which moves it to the top).
	const openSignature = $derived(
		getOpenSessions()
			.map((s) => `${s.id}:${s.title}:${s.status}`)
			.join('|')
	);
	$effect(() => {
		void openSignature;
		void refresh();
	});

	function toggleOpen() {
		open = !open;
		if (!isNarrowScreen()) updateSettings({ codeSidebarOpen: open });
	}

	function startResize(event: MouseEvent) {
		startDragResize(event, {
			width,
			widens: 'right',
			clamp: (w) => Math.max(MIN_WIDTH, Math.min(MAX_WIDTH, w)),
			onResize: (w) => (width = w),
			onDone: (w) => updateSettings({ codeSidebarWidth: w })
		});
	}

	async function openOne(id: string) {
		try {
			await openSession(id);
		} catch (e) {
			showToast(`Couldn't open that session: ${errMessage(e)}`, { kind: 'error' });
		}
	}

	// Right-click menu, rename and delete.
	/** The Open menu: any file, or a folder of models, images and sounds. */
	let modelMenu = $state<{ x: number; y: number } | null>(null);

	function toggleModelMenu(e: MouseEvent): void {
		e.stopPropagation();
		const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
		modelMenu = modelMenu ? null : { x: r.left, y: r.bottom + 4 };
	}
	let renamingId = $state<string | null>(null);
	let renameText = $state('');
	let renameInput = $state<HTMLInputElement | null>(null);
	let deleting = $state<CodeSessionSummary | null>(null);
	/** The worktree the delete dialog offers to remove with the session. */
	const offeredWorktree = $derived(deleting ? worktreeOffer(deleting, list) : null);
	let removeWorktree = $state(true);

	function menuItems(session: CodeSessionSummary): RowMenuItem[] {
		if (selecting) return [];
		return [
			{ label: 'Rename', run: () => void startRename(session) },
			{
				label: 'Delete…',
				danger: true,
				run: () => {
					deleting = session;
					removeWorktree = true;
				}
			}
		];
	}

	async function startRename(session: CodeSessionSummary) {
		renamingId = session.id;
		renameText = isUnsetTitle(session.title) ? '' : session.title;
		await tick();
		renameInput?.select();
	}

	async function commitRename() {
		const id = renamingId;
		renamingId = null;
		const title = renameText.trim();
		const session = list.find((s) => s.id === id);
		if (!id || !session || !title || title === session.title) return;
		try {
			const live = getOpenSessions().find((s) => s.id === id);
			if (live) await live.rename(title);
			else await updateCodeSessionMeta(id, { title });
			await refresh();
		} catch (e) {
			showToast(`Couldn't rename: ${errMessage(e)}`, { kind: 'error' });
		}
	}

	async function confirmDelete() {
		const session = deleting;
		const worktree = offeredWorktree && removeWorktree ? offeredWorktree : null;
		deleting = null;
		if (!session) return;
		try {
			const done = await deleteSession(session.id, {
				removeWorktree: worktree,
				wslDistro: session.wsl_distro
			});
			if (!done) {
				showToast('That session is open in its own window. Close it there first.');
				return;
			}
			if (worktree && done.worktree) {
				showToast(worktreeOutcome(done.worktree, worktree), {
					kind: done.worktree.kind === 'removed' ? 'success' : 'info'
				});
			}
			await refresh();
		} catch (e) {
			showToast(`Couldn't delete: ${errMessage(e)}`, { kind: 'error' });
		}
	}

	// --- selecting ----------------------------------------------------------

	const shownPeers = $derived(
		peerViews()
			.filter(showsCodeSection)
			.map((peer) => ({ peer, sessions: peerSessionsShown(peer, filter) }))
	);

	/** Every row on screen that can be selected, in order: none inside a closed folder. */
	const selection = new RowSelection(() => [
		...entries.flatMap((e) =>
			e.kind === 'session'
				? [rowKey('local', e.session.id)]
				: collapsedRoots[e.key]
					? []
					: e.sessions.map((s) => rowKey('local', s.id))
		),
		...shownPeers.flatMap(({ peer, sessions }) =>
			sessions.filter((s) => !s.offline).map((s) => rowKey(peer.id, s.id))
		)
	]);
	const selecting = $derived(selection.selecting);
	let confirmingSelected = $state(false);

	/** Delete the selected sessions. Their folders and worktrees stay. */
	async function deleteSelected() {
		confirmingSelected = false;
		let inWindows = 0;
		const failures = await selection.removeSelected(async (where, id) => {
			if (where === 'local') {
				const session = list.find((s) => s.id === id);
				const done = await deleteSession(id, {
					removeWorktree: null,
					wslDistro: session?.wsl_distro
				});
				if (!done) inWindows++;
			} else {
				const view = shownPeers.find((p) => p.peer.id === where)?.peer;
				if (view) await deleteRemoteSession(view, id);
			}
		});
		await refresh();
		if (failures.length) {
			showToast(`Couldn't delete ${failures.length} of them: ${failures[0]}`, { kind: 'error' });
		}
		if (inWindows) {
			showToast(
				inWindows === 1
					? 'One is open in a window of its own. Close it there first.'
					: `${inWindows} are open in windows of their own. Close them there first.`
			);
		}
	}

	/** A session is being opened: on a phone the list would cover it. */
	function picked() {
		if (isNarrowScreen()) open = false;
	}

	function openRow(s: CodeSessionSummary, event: MouseEvent) {
		if (selecting) return selection.toggle(rowKey('local', s.id), event.shiftKey);
		void openOne(s.id);
		picked();
	}

	// "5m ago" goes stale while the list sits open; tick it each minute.
	let now = $state(Date.now());
	$effect(() => {
		const timer = setInterval(() => (now = Date.now()), 60_000);
		return () => clearInterval(timer);
	});
</script>

{#snippet row(s: CodeSessionSummary, grouped: boolean)}
	<li class:selecting>
		{#if selecting}
			<input
				class="select-box"
				type="checkbox"
				aria-label="Select {sessionLabel(s)}"
				checked={selection.has(rowKey('local', s.id))}
				onclick={(e) => selection.toggle(rowKey('local', s.id), e.shiftKey)}
			/>
		{/if}
		{#if renamingId === s.id}
			<input
				class="rename"
				class:grouped
				bind:this={renameInput}
				bind:value={renameText}
				aria-label="Session name"
				onblur={commitRename}
				onkeydown={(e) => {
					if (e.key === 'Enter') void commitRename();
					if (e.key === 'Escape') renamingId = null;
				}}
			/>
		{:else}
			<button
				class="session"
				class:grouped
				class:active={s.id === activeId}
				class:open={openIds.has(s.id)}
				class:elsewhere={elsewhereIds.has(s.id)}
				aria-label={sessionLabel(s)}
				title="{sessionLabel(s)} — {locationLabel(s)}.{s.forked_from
					? ` ${forkedFromTitle(s, list)}.`
					: ''}{elsewhereIds.has(s.id)
					? ' Open in its own window; click to bring it forward.'
					: ''} Right-click to rename or delete; double-click to rename."
				onclick={(e) => openRow(s, e)}
				ondblclick={() => {
					if (!selecting) void startRename(s);
				}}
				use:rowMenu={() => menuItems(s)}
			>
				<span class="name">
					{#if s.forked_from}<span class="fork" data-testid="fork-glyph">
							<BranchGlyph size={11} />
						</span>{/if}{sessionLabel(s)}{#if elsewhereIds.has(s.id)}<span
							class="window-mark"
							data-testid="window-mark"
							title="Open in its own window"
						>
							⧉
						</span>{/if}
				</span>
				<span class="meta">
					{grouped ? '' : `${folderName(s.root)} · `}{lastActive(s.updated_at, now)}
				</span>
			</button>
		{/if}
	</li>
{/snippet}

<svelte:window
	onclick={() => (modelMenu = null)}
	onkeydown={(e) => {
		if (e.key === 'Escape') modelMenu = null;
	}}
/>

{#if open}
	<aside class="sidebar" style="width: {width}px" aria-label="Code sessions">
		<header>
			<button
				class="new"
				onclick={() => {
					onNew();
					picked();
				}}
				title="Start a session in a folder"
			>
				New session
			</button>
			{#if isTauriRuntime()}
				<button
					class="collapse"
					onclick={toggleModelMenu}
					aria-haspopup="menu"
					aria-expanded={modelMenu !== null}
					title="Open a file, or a folder of models, images and sounds, in an editor window"
				>
					Open ▾
				</button>
			{/if}
			<button
				class="collapse"
				class:active={selecting}
				aria-pressed={selecting}
				title="Pick several sessions to delete at once (shift-click for a range)"
				onclick={() => (selecting ? selection.stop() : selection.start())}
			>
				Select
			</button>
			<button
				class="collapse"
				onclick={toggleOpen}
				title="Hide sessions"
				aria-label="Hide sessions"
			>
				‹
			</button>
		</header>
		<div class="filter-row">
			<input
				class="filter"
				type="search"
				placeholder="Search sessions"
				aria-label="Search sessions"
				title="Sessions whose title or folder has every word you type, on each computer"
				bind:value={filter}
				onkeydown={(e) => {
					if (e.key === 'Escape') filter = '';
				}}
			/>
		</div>
		<div class="list">
			{#if loadError}
				<p class="empty">Couldn't load sessions: {loadError}</p>
			{:else if entries.length === 0}
				<p class="empty">{filter.trim() ? 'No sessions match.' : 'No sessions yet.'}</p>
			{/if}
			<ul>
				{#each entries as entry (entry.kind === 'folder' ? `dir:${entry.key}` : entry.session.id)}
					{#if entry.kind === 'session'}
						{@render row(entry.session, false)}
					{:else}
						<li class="group">
							<button
								class="folder"
								title={locationLabel(entry.sessions[0])}
								aria-expanded={!collapsedRoots[entry.key]}
								onclick={() => (collapsedRoots[entry.key] = !collapsedRoots[entry.key])}
							>
								<span class="chev">{collapsedRoots[entry.key] ? '▸' : '▾'}</span>
								<span class="folder-name">{entry.name}</span>
								<span class="count">{entry.sessions.length}</span>
							</button>
							{#if !collapsedRoots[entry.key]}
								<ul>
									{#each entry.sessions as s (s.id)}
										{@render row(s, true)}
									{/each}
								</ul>
							{/if}
						</li>
					{/if}
				{/each}
			</ul>
			{#each shownPeers as { peer, sessions } (peer.id)}
				<PeerSessionSection
					{peer}
					{sessions}
					{activeId}
					{openIds}
					{now}
					{selecting}
					isSelected={(id) => selection.has(rowKey(peer.id, id))}
					ontoggle={(id, range) => selection.toggle(rowKey(peer.id, id), range)}
					onopen={picked}
				/>
			{/each}
		</div>
		{#if selecting}
			<SelectFooter
				count={selection.keys.length}
				onselectall={() => selection.selectAllShown()}
				ondelete={() => (confirmingSelected = true)}
				oncancel={() => selection.stop()}
			/>
		{/if}
		<button
			class="resize-handle"
			onmousedown={startResize}
			aria-label="Drag to resize"
			title="Drag to resize"
		></button>
	</aside>
{:else}
	<button class="rail" onclick={toggleOpen} title="Show sessions" aria-label="Show sessions">
		<span class="rail-glyph">›</span>
		<span class="rail-label">Sessions</span>
	</button>
{/if}

{#if modelMenu}
	<div class="menu" role="menu" style="left: {modelMenu.x}px; top: {modelMenu.y}px">
		<button
			role="menuitem"
			title="A model, image or sound opens in its viewer, anything else as text"
			onclick={() => void openFile()}
		>
			File…
		</button>
		<button
			role="menuitem"
			title="Opens the first model, image or sound, with the rest listed beside it"
			onclick={() => void openFolder()}
		>
			Folder…
		</button>
	</div>
{/if}

<ConfirmDialog
	open={confirmingSelected}
	title="Delete {selection.keys.length} sessions?"
	message="{selection.countsByComputer(
		shownPeers.map(({ peer }) => ({ id: peer.id, name: peer.config.name }))
	)}: deleted with their conversations. Files in their folders, and any worktrees, stay."
	confirmLabel="Delete"
	destructive
	onconfirm={() => void deleteSelected()}
	oncancel={() => (confirmingSelected = false)}
/>

<ConfirmDialog
	open={deleting !== null}
	title="Delete session?"
	message={deleting
		? `"${sessionLabel(deleting)}" and its conversation will be deleted. Files in the folder stay.`
		: ''}
	confirmLabel="Delete"
	destructive
	onconfirm={confirmDelete}
	oncancel={() => (deleting = null)}
>
	{#if offeredWorktree}
		<label
			class="worktree-option"
			title="Removed only if it has no uncommitted or untracked files; otherwise it is kept. Its branch is kept either way."
		>
			<input type="checkbox" bind:checked={removeWorktree} />
			<span>Also remove its worktree <code>{offeredWorktree}</code></span>
		</label>
	{/if}
</ConfirmDialog>

<style>
	.worktree-option {
		display: flex;
		align-items: flex-start;
		gap: 8px;
		font-size: 0.82rem;
		color: var(--text-secondary);
	}

	.worktree-option code {
		word-break: break-all;
	}

	.sidebar {
		position: relative;
		display: flex;
		flex-direction: column;
		flex-shrink: 0;
		min-height: 0;
		border-right: 1px solid var(--border);
		background: var(--bg-secondary);
	}
	@media (max-width: 720px) {
		.sidebar {
			position: absolute;
			inset: 0 auto 0 0;
			z-index: 6;
			max-width: 85%;
			box-shadow: 4px 0 16px rgba(0, 0, 0, 0.2);
		}
	}

	header {
		display: flex;
		gap: 6px;
		padding: 8px;
		border-bottom: 1px solid var(--border);
	}

	/* Filled, so accent-contrast. */
	.new {
		flex: 1;
		appearance: none;
		background: var(--accent);
		color: var(--accent-contrast);
		border: 1px solid var(--accent);
		border-radius: 6px;
		padding: 6px 10px;
		font-size: 0.8rem;
		font-weight: 500;
		cursor: pointer;
	}

	.collapse {
		appearance: none;
		background: none;
		border: 1px solid var(--border);
		border-radius: 6px;
		color: var(--text-secondary);
		cursor: pointer;
		padding: 0 8px;
	}

	.collapse:hover {
		color: var(--text-primary);
	}

	.collapse.active {
		border-color: var(--accent);
		color: var(--text-primary);
	}

	li.selecting {
		display: flex;
		align-items: center;
	}

	.select-box {
		margin: 0 2px 0 6px;
		flex-shrink: 0;
	}

	li.selecting > .session {
		flex: 1;
		min-width: 0;
	}

	.filter-row {
		padding: 6px 8px 2px;
	}

	.filter {
		width: 100%;
		box-sizing: border-box;
		padding: 5px 8px;
		font-size: 0.8rem;
	}

	.list {
		flex: 1 1 auto;
		min-height: 0;
		overflow-y: auto;
		padding: 6px 4px 12px;
	}

	.empty {
		color: var(--text-secondary);
		font-size: 0.8rem;
		padding: 8px;
		margin: 0;
	}

	.folder {
		display: flex;
		align-items: center;
		gap: 4px;
		width: 100%;
		appearance: none;
		background: none;
		border: 0;
		padding: 6px 6px 4px;
		color: var(--text-secondary);
		font-size: 0.72rem;
		font-weight: 600;
		letter-spacing: 0.04em;
		text-transform: uppercase;
		cursor: pointer;
		text-align: left;
	}

	.folder:hover {
		color: var(--text-primary);
	}

	.chev {
		font-size: 0.65rem;
		width: 10px;
	}

	.folder-name {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.count {
		margin-left: auto;
		font-weight: 500;
		letter-spacing: 0;
	}

	ul {
		list-style: none;
		margin: 0;
		padding: 0;
	}

	.session {
		display: flex;
		flex-direction: column;
		gap: 1px;
		width: 100%;
		appearance: none;
		background: none;
		border: 0;
		border-left: 2px solid transparent;
		border-radius: 0 4px 4px 0;
		padding: 5px 8px;
		font-size: 0.8rem;
		color: var(--text-secondary);
		text-align: left;
		cursor: pointer;
	}

	.session.grouped {
		padding-left: 18px;
	}

	.name,
	.meta {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.fork {
		display: inline-flex;
		vertical-align: -1px;
		margin-right: 4px;
		color: var(--accent);
	}

	.window-mark {
		margin-left: 5px;
		font-size: 0.75rem;
		color: var(--text-secondary);
	}

	.meta {
		font-size: 0.7rem;
		color: var(--text-secondary);
		opacity: 0.8;
	}

	.session:hover {
		background: var(--bg-primary);
		color: var(--text-primary);
	}

	.session.open {
		color: var(--text-primary);
	}

	.session.active {
		background: var(--accent-soft);
		border-left-color: var(--accent);
		color: var(--text-primary);
	}

	.rename {
		width: calc(100% - 12px);
		margin: 2px 4px 2px 8px;
		padding: 3px 6px;
		font-size: 0.8rem;
		border: 1px solid var(--accent);
		border-radius: 4px;
		background: var(--bg-input);
		color: var(--text-primary);
		outline: none;
	}

	.rename.grouped {
		width: calc(100% - 22px);
		margin-left: 18px;
	}

	.resize-handle {
		position: absolute;
		right: -3px;
		top: 0;
		bottom: 0;
		width: 6px;
		background: transparent;
		border: 0;
		padding: 0;
		cursor: col-resize;
		z-index: 5;
	}

	.resize-handle:hover,
	.resize-handle:active {
		background: color-mix(in srgb, var(--accent) 40%, transparent);
	}

	.rail {
		appearance: none;
		display: flex;
		flex-direction: column;
		align-items: center;
		gap: 8px;
		padding: 12px 4px;
		width: 28px;
		flex-shrink: 0;
		border: 0;
		border-right: 1px solid var(--border);
		background: var(--bg-secondary);
		color: var(--text-secondary);
		cursor: pointer;
	}

	.rail:hover {
		color: var(--text-primary);
	}

	.rail-glyph {
		font-size: 1.2rem;
		line-height: 1;
	}

	.rail-label {
		writing-mode: vertical-rl;
		transform: rotate(180deg);
		font-size: 0.75rem;
		letter-spacing: 0.05em;
		text-transform: uppercase;
	}

	.menu {
		position: fixed;
		z-index: 1000;
		display: flex;
		flex-direction: column;
		min-width: 120px;
		padding: 4px;
		background: var(--bg-primary);
		border: 1px solid var(--border);
		border-radius: 6px;
		box-shadow: 0 6px 18px rgba(0, 0, 0, 0.25);
	}

	.menu button {
		appearance: none;
		background: none;
		border: 0;
		border-radius: 4px;
		padding: 6px 10px;
		text-align: left;
		font-size: 0.8rem;
		color: var(--text-primary);
		cursor: pointer;
	}

	.menu button:hover {
		background: var(--bg-secondary);
	}
</style>
