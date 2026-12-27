<script lang="ts">
	/**
	 * Notebooks on paired computers (Settings → Other computers), a group
	 * per computer under this one's. Read live from that computer while it's
	 * on; nothing is copied here. Right-click one (or double-click it) to
	 * rename it there; the menu also pins it or moves it to that computer's
	 * Trash, as for this computer's notebooks.
	 */
	import { peerViews, type PeerView } from '#lib/peers/store.svelte.ts';
	import { peerBackend } from '#lib/notebooks/backend.svelte.ts';
	import type { NotebookSummary } from '#lib/notebooks/api.ts';
	import {
		closeNotebook,
		getOpenBackend,
		getOpenNotebookId,
		openNotebookOn
	} from '#lib/stores/notebooks.svelte.ts';
	import { rowMenu } from '#lib/actions/rowMenu.ts';
	import type { RowMenuItem } from '#lib/stores/rowMenu.svelte.ts';
	import { showToast } from '#lib/stores/toasts.svelte.ts';
	import { focusOnMount } from '#lib/utils/focusOnMount.ts';
	import { errMessage } from '#lib/utils/error.ts';

	let { onopen = () => {} }: { /** One here is being opened. */ onopen?: () => void } = $props();

	const peers = $derived(peerViews().filter((p) => !p.client.notebooksOff || !p.online));

	let lists = $state<Record<string, NotebookSummary[] | null>>({});
	let closed = $state<Record<string, boolean>>({});

	async function load(peer: PeerView) {
		try {
			lists[peer.id] = await peerBackend(peer.id, peer.config.name, peer.client).list();
		} catch (e) {
			console.warn('notebooks on another computer', e);
			lists[peer.id] = null;
		}
	}

	$effect(() => {
		for (const p of peers) {
			if (p.online && !p.client.notebooksOff && lists[p.id] === undefined) void load(p);
		}
	});

	// A notebook made or changed there shows here.
	$effect(() => {
		const offs = peers.map((p) => p.client.onNotebookChanged(() => void load(p)));
		return () => offs.forEach((off) => off());
	});

	const backendOf = (peer: PeerView) => peerBackend(peer.id, peer.config.name, peer.client);

	function open(peer: PeerView, id: string) {
		onopen();
		void openNotebookOn(backendOf(peer), id, undefined, undefined, peer.client);
	}

	const isOpen = (peer: PeerView, id: string) =>
		getOpenBackend().peerId === peer.id && getOpenNotebookId() === id;

	/** Do `what` on that computer, then read its list again. */
	function act(peer: PeerView, what: string, run: () => Promise<unknown>, done?: string): void {
		void run()
			.then(() => {
				if (done) showToast(done);
			})
			.catch((e: unknown) => showToast(`Couldn't ${what}: ${errMessage(e)}`, { kind: 'error' }))
			.finally(() => void load(peer));
	}

	let renaming = $state<{ peerId: string; id: string } | null>(null);
	let renameText = $state('');

	function startRename(peer: PeerView, nb: NotebookSummary): void {
		renaming = { peerId: peer.id, id: nb.id };
		renameText = nb.title;
	}

	function finishRename(peer: PeerView, nb: NotebookSummary): void {
		// Enter, then the blur as the box goes: once.
		if (!renaming) return;
		const title = renameText.trim();
		renaming = null;
		if (title && title !== nb.title) {
			act(peer, 'rename it', () => backendOf(peer).rename(nb.id, title));
		}
	}

	function menuItems(peer: PeerView, nb: NotebookSummary): RowMenuItem[] {
		const name = peer.config.name;
		return [
			{ label: 'Rename', run: () => startRename(peer, nb) },
			{
				label: nb.pinned ? 'Unpin' : 'Pin to top',
				run: () => act(peer, 'pin it', () => backendOf(peer).setPinned(nb.id, !nb.pinned))
			},
			{
				label: 'Move to Trash',
				danger: true,
				title: `Kept in Trash on ${name} for 30 days; restore it there`,
				run: () => {
					if (isOpen(peer, nb.id)) closeNotebook();
					act(peer, 'delete it', () => backendOf(peer).trash(nb.id), `Moved to Trash on ${name}.`);
				}
			}
		];
	}
</script>

{#each peers as peer (peer.id)}
	<div class="peer" class:offline={!peer.online}>
		<button
			class="head"
			onclick={() => (closed[peer.id] = !closed[peer.id])}
			aria-expanded={!closed[peer.id]}
		>
			<span>{closed[peer.id] ? '▸' : '▾'} {peer.config.name}</span>
			{#if !peer.online}<span class="state">Offline</span>{/if}
		</button>
		{#if !closed[peer.id] && peer.online}
			<ul>
				{#each lists[peer.id] ?? [] as nb (nb.id)}
					<li>
						{#if renaming?.peerId === peer.id && renaming.id === nb.id}
							<input
								class="rename"
								use:focusOnMount
								bind:value={renameText}
								aria-label="Notebook title"
								onblur={() => finishRename(peer, nb)}
								onkeydown={(e) => {
									if (e.key === 'Enter') finishRename(peer, nb);
									if (e.key === 'Escape') renaming = null;
								}}
							/>
						{:else}
							<button
								class="item"
								class:active={isOpen(peer, nb.id)}
								title="{nb.title} on {peer.config.name} — right-click to rename, pin or delete"
								onclick={() => open(peer, nb.id)}
								ondblclick={() => startRename(peer, nb)}
								use:rowMenu={() => menuItems(peer, nb)}
							>
								<span class="name">{nb.pinned ? '📌 ' : ''}{nb.title}</span>
								<span class="meta">{nb.card_count} cards</span>
							</button>
						{/if}
					</li>
				{:else}
					<li class="empty">{lists[peer.id] === undefined ? 'Loading…' : 'No notebooks.'}</li>
				{/each}
			</ul>
		{/if}
	</div>
{/each}

<style>
	.peer {
		margin-top: 6px;
		padding: 0 6px;
	}

	.peer.offline {
		opacity: 0.6;
	}

	.head {
		display: flex;
		justify-content: space-between;
		width: 100%;
		border: none;
		background: none;
		color: var(--text-secondary);
		cursor: pointer;
		font-size: 0.8rem;
		font-weight: 600;
		padding: 6px 8px 2px;
		text-align: left;
	}

	.state {
		font-weight: normal;
	}

	ul {
		list-style: none;
		margin: 0;
		padding: 0;
	}

	.item {
		display: flex;
		flex-direction: column;
		width: 100%;
		text-align: left;
		border: none;
		border-radius: 6px;
		background: none;
		color: var(--text-primary);
		cursor: pointer;
		padding: 6px 8px;
	}

	.rename {
		width: 100%;
		box-sizing: border-box;
		margin: 2px 0;
		padding: 5px 8px;
		font-size: 0.9rem;
		border: 1px solid var(--accent);
		border-radius: 6px;
		background: var(--bg-input);
		color: var(--text-primary);
		outline: none;
	}

	.item:hover {
		background: var(--bg-primary);
	}

	.item.active {
		background: var(--accent-soft);
	}

	.name {
		font-size: 0.9rem;
	}

	.meta,
	.empty {
		color: var(--text-muted);
		font-size: 0.75rem;
	}

	.empty {
		padding: 4px 8px;
	}
</style>
