<script lang="ts">
	/**
	 * Inbox, from an Important emails card's menu: every message in the
	 * account's INBOX, newest first, a page at a time. Open, Ask about this,
	 * Draft reply and Delete work as they do on the card. Listing leaves
	 * messages unread; opening one marks it read on the server.
	 */
	import { untrack } from 'svelte';
	import Modal from '#lib/components/Modal.svelte';
	import EmailReader from '#lib/components/home/EmailReader.svelte';
	import DraftReply from '#lib/components/home/DraftReply.svelte';
	import ItemActions, { type ItemAction } from '#lib/components/home/ItemActions.svelte';
	import { emailCall, type EmailListing } from '#lib/agent/tools/email.ts';
	import { closeInbox, inboxAccountIds } from '#lib/home/emailInbox.svelte.ts';
	import { trashEmail } from '#lib/home/trashedEmails.svelte.ts';
	import { askAbout } from '#lib/home/askAbout.ts';
	import { lastActive } from '#lib/code/sessionList.ts';
	import { rpc } from '#lib/ipc/rpc.ts';
	import { getSettings, type EmailAccount } from '#lib/stores/settings.ts';
	import { errMessage } from '#lib/utils/error.ts';

	/** Messages a page asks for; Rust's most. */
	const PAGE = 50;

	const ids = $derived(inboxAccountIds());
	/** The card's accounts still in Settings, or every enabled one when none is. */
	const accounts = $derived.by((): EmailAccount[] => {
		if (!ids) return [];
		const all = getSettings().integrations.email.accounts;
		const mine = all.filter((a) => ids.includes(a.id));
		return mine.length > 0 ? mine : all.filter((a) => a.enabled);
	});

	let accountId = $state<string | null>(null);
	const account = $derived(accounts.find((a) => a.id === accountId) ?? accounts[0]);

	let messages = $state<EmailListing[]>([]);
	let loading = $state(false);
	let more = $state(false);
	let error = $state<string | null>(null);
	let reading = $state<EmailListing | null>(null);
	let drafting = $state<string | null>(null);
	let deleting = $state<string | null>(null);
	let abort: AbortController | null = null;

	/** Opened in the reader: bold off at once, and `\Seen` on the server. */
	function markRead(acct: EmailAccount, m: EmailListing) {
		if (m.seen) return;
		m.seen = true;
		void rpc.email_mark_read({ account: acct, messageId: m.messageId }).catch((e) => {
			m.seen = false;
			console.warn(`Couldn't mark the message read: ${errMessage(e)}`);
		});
	}

	/** As Rust orders a page. Dates are RFC 3339 in UTC, or empty. */
	function newestFirst(list: EmailListing[]): EmailListing[] {
		return list.sort((a, b) => (a.date < b.date ? 1 : a.date > b.date ? -1 : 0));
	}

	/**
	 * The handle the next page starts below: the lowest UID (`validity:uid`).
	 * Not the last row, which has the oldest date: an old message moved back
	 * into the inbox gets the newest UID.
	 */
	function lowestHandle(): string | undefined {
		const uid = (m: EmailListing) => Number(m.messageId.split(':').at(-1));
		return messages.reduce<EmailListing | undefined>(
			(low, m) => (low && uid(low) <= uid(m) ? low : m),
			undefined
		)?.messageId;
	}

	async function load(before?: string) {
		const acct = account;
		if (!acct) return;
		abort?.abort();
		const controller = new AbortController();
		abort = controller;
		loading = true;
		error = null;
		try {
			const page = await emailCall<EmailListing[]>(
				'email_list_recent',
				{ account: acct, folder: 'inbox', maxResults: PAGE, before },
				controller.signal
			);
			if (controller.signal.aborted) return;
			messages = before ? newestFirst([...messages, ...page]) : page;
			more = page.length >= PAGE;
		} catch (e) {
			if (!controller.signal.aborted) error = `Couldn't list the inbox: ${errMessage(e)}`;
		} finally {
			if (abort === controller) {
				loading = false;
				abort = null;
			}
		}
	}

	// A fresh list whenever the dialog opens or the account changes.
	// Keyed on the id: a settings save makes new account objects.
	const accountKey = $derived(ids ? account?.id : undefined);
	$effect(() => {
		if (!accountKey) return;
		untrack(() => {
			messages = [];
			more = false;
			void load();
		});
		return () => abort?.abort();
	});

	function close() {
		reading = null;
		drafting = null;
		deleting = null;
		closeInbox();
	}

	async function remove(m: EmailListing) {
		deleting = null;
		if (!account) return;
		try {
			await trashEmail(account, `${m.accountId}|${m.messageId}`, m.messageId);
			messages = messages.filter((x) => x.messageId !== m.messageId);
		} catch (e) {
			error = `Couldn't delete "${m.subject || '(no subject)'}": ${errMessage(e)}`;
		}
	}

	function actions(m: EmailListing): ItemAction[] {
		const noSend = account?.sendEnabled
			? undefined
			: 'Turn on Allow sending in Settings → Integrations → Email';
		return [
			{ label: 'Open', run: () => (reading = m) },
			{
				label: 'Ask about this',
				run: () => {
					close();
					askAbout('Inbox', {
						kind: 'email',
						item: {
							id: `${m.accountId}|${m.messageId}`,
							why: '',
							source: {
								accountId: m.accountId,
								messageId: m.messageId,
								from: sender(m),
								subject: m.subject,
								date: m.date,
								snippet: m.snippet
							}
						}
					});
				}
			},
			{ label: 'Draft reply', run: () => (drafting = m.messageId), disabledReason: noSend },
			{ label: 'Delete', run: () => (deleting = m.messageId) }
		];
	}

	function sender(m: EmailListing): string {
		return m.fromName ? `${m.fromName} <${m.fromEmail}>` : m.fromEmail;
	}

	function when(date: string): string {
		const at = Date.parse(date);
		return Number.isNaN(at) ? '' : lastActive(at);
	}
</script>

{#if ids && reading && account}
	{@const m = reading}
	<EmailReader
		{account}
		messageId={m.messageId}
		onloaded={() => markRead(account, m)}
		ondraft={account.sendEnabled
			? () => {
					reading = null;
					drafting = m.messageId;
				}
			: undefined}
		onclose={() => (reading = null)}
	/>
{:else if ids}
	<Modal open title="Inbox" dismissable onclose={close} maxWidth={720}>
		{#if !account}
			<p class="muted">Add an email account in Settings → Integrations → Email.</p>
		{:else}
			<div class="bar">
				{#if accounts.length > 1}
					<select
						aria-label="Account"
						value={account.id}
						onchange={(e) => (accountId = e.currentTarget.value)}
					>
						{#each accounts as a (a.id)}
							<option value={a.id}>{a.emailAddress || a.label}</option>
						{/each}
					</select>
				{:else}
					<span class="muted">{account.emailAddress || account.label}</span>
				{/if}
				<button type="button" class="btn" onclick={() => void load()} disabled={loading}>
					Refresh
				</button>
			</div>
			{#if error}
				<p class="error" title={error}>{error}</p>
			{/if}
			<ul class="list">
				{#each messages as m (m.messageId)}
					<li class:unread={!m.seen}>
						<div class="row">
							<button
								class="open"
								aria-label={`Open ${m.subject || '(no subject)'}`}
								onclick={() => (reading = m)}
							>
								<span class="line">
									<span class="from">{m.fromName || m.fromEmail}</span>
									<span class="date">{when(m.date)}</span>
								</span>
								<span class="subject">{m.subject || '(no subject)'}</span>
								<span class="snippet">{m.snippet}</span>
							</button>
							<ItemActions label={m.subject} actions={actions(m)} />
						</div>
						{#if deleting === m.messageId}
							<div class="confirm">
								<span>Move to Trash?</span>
								<button type="button" class="btn" onclick={() => (deleting = null)}>
									Cancel
								</button>
								<button type="button" class="btn btn-danger" onclick={() => void remove(m)}>
									Move to Trash
								</button>
							</div>
						{/if}
						{#if drafting === m.messageId}
							<DraftReply {account} messageId={m.messageId} onclose={() => (drafting = null)} />
						{/if}
					</li>
				{/each}
			</ul>
			{#if loading}
				<p class="muted">Reading…</p>
			{:else if messages.length === 0 && !error}
				<p class="muted">The inbox is empty.</p>
			{:else if more}
				<button type="button" class="btn more" onclick={() => void load(lowestHandle())}>
					Show more
				</button>
			{/if}
		{/if}
	</Modal>
{/if}

<style>
	.bar {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
		margin-bottom: 8px;
	}

	.list {
		max-height: 60vh;
		overflow-y: auto;
		margin: 0;
		padding: 0;
		list-style: none;
	}

	li + li {
		border-top: 1px solid var(--border);
	}

	.row {
		display: flex;
		align-items: flex-start;
		gap: 6px;
		padding: 6px 0;
	}

	.open {
		display: flex;
		flex: 1;
		flex-direction: column;
		min-width: 0;
		padding: 2px 4px;
		border: none;
		border-radius: 4px;
		background: none;
		color: inherit;
		font: inherit;
		text-align: left;
		cursor: pointer;
	}

	.open:hover {
		background: var(--bg-primary);
	}

	.line {
		display: flex;
		gap: 8px;
		justify-content: space-between;
	}

	.from,
	.subject,
	.snippet {
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.unread .from,
	.unread .subject {
		font-weight: 600;
	}

	.date {
		flex-shrink: 0;
		font-size: 0.75rem;
	}

	.snippet {
		font-size: 0.8rem;
	}

	.date,
	.snippet,
	.muted {
		color: var(--text-secondary);
	}

	.confirm {
		display: flex;
		align-items: center;
		justify-content: flex-end;
		gap: 8px;
		padding-bottom: 6px;
		font-size: 0.85rem;
	}

	.more {
		display: block;
		margin: 8px auto 0;
	}

	.error {
		color: var(--error-text);
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
</style>
