<script lang="ts">
	/**
	 * The Notebooks tab: the notebook list on the left, the open notebook (or
	 * Trash) in the middle, and the notebook's agent chat on the right. On a
	 * phone the notebook has the screen, and the other two open over it.
	 */
	import { onMount } from 'svelte';
	import NotebookList from '#lib/components/notebooks/NotebookList.svelte';
	import NotebookView from '#lib/components/notebooks/NotebookView.svelte';
	import TrashView from '#lib/components/notebooks/TrashView.svelte';
	import SourceBadge from '#lib/components/notebooks/SourceBadge.svelte';
	import CardHistory from '#lib/components/notebooks/CardHistory.svelte';
	import NotebookChatPanel from '#lib/components/notebooks/NotebookChatPanel.svelte';
	import PeerNotebooks from '#lib/components/notebooks/PeerNotebooks.svelte';
	import { PeerNotebookChat } from '#lib/notebooks/backend.svelte.ts';
	import {
		getOpenPeerChat,
		isNotebookChatOpen,
		setNotebookChatOpen,
		setOpenPeerChat
	} from '#lib/notebooks/chatPanel.svelte.ts';
	import { peerView } from '#lib/peers/store.svelte.ts';
	import type { NotebookCard } from '#lib/notebooks/api.ts';
	import { pickFilesAsCards } from '#lib/notebooks/files.ts';
	import { canWorkThrough, runbookPrompt } from '#lib/notebooks/runbook.ts';
	import { exportNotebook, exportTable, type NotebookFormat } from '#lib/notebooks/export.ts';
	import { importFiles } from '#lib/notebooks/import.ts';
	import { emailNotebook, fileOnGitHub, printNotebook } from '#lib/notebooks/share.ts';
	import { githubReady } from '#lib/github/issues.ts';
	import { canEmail } from '#lib/share/email.ts';
	import { hasSaveDialog } from '#lib/utils/download.ts';
	import { getLiveSettings } from '#lib/stores/settings.ts';
	import {
		emitNotebookChanged,
		openNotebook,
		checkOpenLinks,
		getLinkStatuses,
		isCheckingLinks,
		getOpenBackend,
		getOpenNotebook,
		isNotebookListLoaded,
		isTrashShown,
		loadNotebookList
	} from '#lib/stores/notebooks.svelte.ts';

	onMount(() => {
		if (!isNotebookListLoaded()) void loadNotebookList();
	});

	const open = $derived(getOpenNotebook());
	/** The list, on a phone. */
	let listOpen = $state(false);

	const EXPORTS: [NotebookFormat, string][] = [
		['pdf', 'PDF'],
		['docx', 'Word'],
		['odt', 'OpenDocument'],
		['html', 'web page'],
		['markdown', 'Markdown'],
		['ipynb', 'Jupyter notebook']
	];

	/** Print, and Email when an account can send. */
	function shareItems(id: string, card?: NotebookCard) {
		const what = card ? ' card' : '';
		const items = [{ label: `Print${what}…`, run: () => void printNotebook(id, card) }];
		if (canEmail(getLiveSettings())) {
			items.push({ label: `Email${what}…`, run: () => void emailNotebook(id, card) });
		}
		if (githubReady()) {
			items.push(
				{
					label: `File${what} as GitHub issue…`,
					run: () => void fileOnGitHub(id, card, 'issue')
				},
				{
					label: `Add${what} to a GitHub issue…`,
					run: () => void fileOnGitHub(id, card, 'comment')
				}
			);
		}
		return items;
	}

	function notebookMenu(id: string) {
		return [
			...shareItems(id),
			...(open?.cards.some(canWorkThrough)
				? [{ label: 'Work through in Shell…', run: () => void workThroughInShell() }]
				: []),
			...EXPORTS.map(([format, name]) => ({
				label: `Export as ${name}…`,
				run: () => void exportNotebook(id, format)
			})),
			{
				label: isCheckingLinks() ? 'Checking links…' : 'Check links',
				run: () => void checkOpenLinks()
			},
			{
				label: 'Refresh on a schedule…',
				run: () =>
					void import('#lib/agent/jobs/openDraft.ts').then(({ openJobDraft }) =>
						openJobDraft({
							jobType: 'notebook_refresh',
							name: `Refresh ${open?.notebook.title ?? 'notebook'}`,
							workingDir: '',
							config: { notebookId: id, instruction: '' }
						})
					)
			},
			{
				label: 'Import into this notebook…',
				run: () =>
					void importFiles(id).then((done) => {
						if (done) emitNotebookChanged(done);
					})
			}
		];
	}

	function cardMenu(card: NotebookCard) {
		const items: { label: string; run: () => void }[] = [
			{
				label: 'History…',
				run: () => {
					historyFor = card;
				}
			}
		];
		if (getOpenBackend().kind === 'local' && open) {
			items.push(...shareItems(open.notebook.id, card));
		}
		if (canWorkThrough(card) && getOpenBackend().kind === 'local' && open) {
			items.push({ label: 'Work through in Shell…', run: () => void workThroughInShell(card.id) });
		}
		if (card.kind === 'table' && getOpenBackend().kind === 'local') {
			items.push(
				{ label: 'Export table as CSV…', run: () => void exportTable(card, 'csv') },
				...(hasSaveDialog()
					? [{ label: 'Export table as Excel…', run: () => void exportTable(card, 'xlsx') }]
					: [])
			);
		}
		return items;
	}

	/**
	 * A new Shell tab with a message drafted to work through one card's steps,
	 * or every step card in the open notebook when `cardId` is unset.
	 */
	async function workThroughInShell(cardId?: string) {
		if (!open) return;
		const draft = runbookPrompt({
			notebookId: open.notebook.id,
			notebookTitle: open.notebook.title,
			cards: open.cards,
			cardId
		});
		if (!draft) return;
		const { openShellWithDraft } = await import('#lib/stores/shell.svelte.ts');
		openShellWithDraft(draft);
	}

	async function importNew() {
		const id = await importFiles(null);
		if (id) {
			await loadNotebookList();
			await openNotebook(id);
		}
	}

	const brokenLinks = $derived(
		Object.values(getLinkStatuses()).filter((l) => l.state === 'broken')
	);
	const brokenCount = $derived(brokenLinks.length);
	const brokenTitle = $derived(brokenLinks.map((l) => `${l.url} — ${l.status}`).join('\n'));

	/** Which broken link the banner showed last; each click moves to the next. */
	let brokenShown = -1;

	function showNextBroken() {
		const found = [...document.querySelectorAll<HTMLElement>('.notebooks .link-broken')];
		if (found.length === 0) return;
		brokenShown = (brokenShown + 1) % found.length;
		const el = found[brokenShown];
		el.scrollIntoView({ block: 'center', behavior: 'smooth' });
		// A link already on screen doesn't move, so mark it too.
		el.classList.remove('link-flash');
		void el.offsetWidth;
		el.classList.add('link-flash');
		el.addEventListener('animationend', () => el.classList.remove('link-flash'), { once: true });
	}

	// The open notebook's chat, when it's on another computer.
	$effect(() => {
		const be = getOpenBackend();
		const id = open?.notebook.id;
		const client = be.peerId ? peerView(be.peerId)?.client : undefined;
		if (!client || !id) return;
		const chat = new PeerNotebookChat(client, id);
		setOpenPeerChat(chat);
		return () => {
			chat.dispose();
			setOpenPeerChat(null);
		};
	});

	/** The card whose History is showing. */
	let historyFor = $state<NotebookCard | null>(null);
</script>

<div class="notebooks">
	<NotebookList bind:open={listOpen} onimport={() => void importNew()}>
		{#snippet more()}
			<PeerNotebooks onopen={() => (listOpen = false)} />
		{/snippet}
	</NotebookList>
	{#if isTrashShown()}
		<TrashView />
	{:else if open}
		<NotebookView
			notebook={open}
			onpickkind={(kind, after) => {
				if (kind === 'image' || kind === 'attachment') void pickFilesAsCards(kind, after);
			}}
			{cardMenu}
			banner={brokenCount > 0 ? brokenBanner : undefined}
			menuItems={getOpenBackend().kind === 'local' ? notebookMenu(open.notebook.id) : []}
		>
			{#snippet cardBadge(card)}
				<SourceBadge {card} />
			{/snippet}
		</NotebookView>
		{#if isNotebookChatOpen()}
			<NotebookChatPanel
				notebookId={open.notebook.id}
				title={open.notebook.title}
				peer={getOpenPeerChat()}
				onclose={() => setNotebookChatOpen(false)}
			/>
		{:else}
			<button
				class="chat-tab"
				onclick={() => setNotebookChatOpen(true)}
				title="Ask about this notebook"
			>
				«&nbsp;Ask
			</button>
		{/if}
	{:else}
		<div class="none">
			<p>Pick a notebook, or make one with + New.</p>
			<button class="show-list" onclick={() => (listOpen = true)}>Show the list</button>
		</div>
	{/if}
</div>
{#snippet brokenBanner()}
	<button class="broken-banner" onclick={showNextBroken} title={brokenTitle}>
		⚠ {brokenCount} broken {brokenCount === 1 ? 'link' : 'links'}
	</button>
{/snippet}
{#if historyFor}
	<CardHistory card={historyFor} onclose={() => (historyFor = null)} />
{/if}

<style>
	.notebooks {
		display: flex;
		flex: 1 1 auto;
		min-height: 0;
		overflow: hidden;
	}

	.chat-tab {
		align-self: flex-start;
		margin: 12px 8px 0 0;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-secondary);
		color: var(--text-secondary);
		cursor: pointer;
		padding: 4px 8px;
		font-size: 0.8rem;
	}

	.none {
		flex: 1;
		display: flex;
		align-items: center;
		justify-content: center;
		color: var(--text-secondary);
	}

	.show-list {
		display: none;
	}

	@media (max-width: 720px) {
		.notebooks {
			position: relative;
		}

		/* The list and the chat (15) open over a menu left open. */
		.notebooks :global(.view .menu) {
			z-index: 10;
		}

		.chat-tab {
			position: absolute;
			right: 12px;
			bottom: 12px;
			margin: 0;
			padding: 8px 14px;
			box-shadow: 0 2px 8px rgba(0, 0, 0, 0.2);
		}

		.none {
			flex-direction: column;
			padding: 0 16px;
			text-align: center;
		}

		.show-list {
			display: block;
			border: 1px solid var(--border);
			border-radius: 6px;
			background: var(--bg-secondary);
			color: var(--text-primary);
			cursor: pointer;
			padding: 8px 14px;
		}
	}

	.broken-banner {
		display: block;
		margin: 0 0 8px;
		border: 1px solid var(--warning);
		border-radius: 6px;
		background: none;
		color: var(--warning);
		cursor: pointer;
		padding: 4px 10px;
		font-size: 0.85rem;
	}
</style>
