<script lang="ts">
	/**
	 * The bundled catalog, with what each entry will cost the user in setup
	 * **before** they commit to adding it.
	 *
	 * That disclosure is the point of this component. Finding out after a
	 * download that the integration needs a Google Cloud project, two enabled
	 * APIs and a browser sign-in is the moment someone abandons it
	 * half-configured — and a half-configured server is worse than none, because
	 * it sits in the list looking broken.
	 *
	 * Shown in a modal (`McpSection`), so a growing catalog scrolls in its own
	 * box instead of stretching Settings → MCP servers. Search and the kind
	 * filter narrow it; each entry has a generic icon (`mcpIcons.ts`).
	 */
	import type { CatalogEntry } from '#lib/ipc/gen/CatalogEntry.ts';
	import type { RuntimeAvailability } from '#lib/ipc/gen/RuntimeAvailability.ts';
	import type { DownloadProgress } from '#lib/ipc/gen/DownloadProgress.ts';
	import { describeSetup } from '#lib/stores/mcpSetup.ts';
	import { mcpIcon } from '#lib/components/settings/mcpIcons.ts';
	import {
		firstPicked,
		offersEditing,
		suiteMemberIds,
		suiteMembers,
		type SuiteAccess
	} from '#lib/stores/mcpSuites.ts';

	interface Props {
		entries: CatalogEntry[];
		/** Ids already configured, so an entry can say so rather than duplicating. */
		installedEntryIds: string[];
		runtimes: RuntimeAvailability | null;
		/** Non-null while an install is running, for the progress line. */
		progress: DownloadProgress | null;
		installingId: string | null;
		oninstall: (entry: CatalogEntry) => void;
		/** A suite's card: add the members picked, signing in at `access`. */
		onaddsuite: (suite: CatalogEntry, members: CatalogEntry[], access: SuiteAccess) => void;
		oncancel: () => void;
	}

	const {
		entries,
		installedEntryIds,
		runtimes,
		progress,
		installingId,
		oninstall,
		onaddsuite,
		oncancel
	}: Props = $props();

	/** What adding an entry takes, which is the choice the filter offers. */
	type Kind = 'local' | 'hosted' | 'app';

	const KINDS: { kind: Kind | 'all'; label: string; title?: string }[] = [
		{ kind: 'all', label: 'All' },
		{
			kind: 'local',
			label: 'Runs on this computer',
			title: 'Installed into Haruspex and run on this computer.'
		},
		{
			kind: 'hosted',
			label: 'Sign in',
			title: 'Hosted by the service. You sign in in your browser; nothing is installed.'
		},
		{
			kind: 'app',
			label: 'Needs an app',
			title: 'Works with an application you install and run yourself.'
		}
	];

	function kindOf(entry: CatalogEntry): Kind {
		if (entry.acquisition.kind === 'remote' || entry.acquisition.kind === 'suite') return 'hosted';
		if (entry.acquisition.kind === 'selfHosted') return 'app';
		return entry.companion ? 'app' : 'local';
	}

	function tagFor(entry: CatalogEntry): string {
		const kind = kindOf(entry);
		if (kind === 'hosted') return 'Sign in';
		if (entry.acquisition.kind === 'selfHosted') return 'Your own server';
		if (kind === 'app') return `Needs ${entry.companion?.app ?? 'an app'}`;
		return 'Runs here';
	}

	let query = $state('');
	let filter = $state<Kind | 'all'>('all');

	/** A suite's members are added from its card, and a replaced entry not at all. */
	const listed = $derived.by(() => {
		const inSuites = suiteMemberIds(entries);
		return entries.filter((e) => !e.replacedBy && !inSuites.has(e.id));
	});

	const shown = $derived.by(() => {
		const q = query.trim().toLowerCase();
		return listed.filter(
			(e) =>
				(filter === 'all' || kindOf(e) === filter) &&
				(!q || searchText(e).toLowerCase().includes(q))
		);
	});

	/** What a search matches: a suite's members' names too, so "Calendar" finds it. */
	function searchText(e: CatalogEntry): string {
		const members = suiteMembers(e, entries).map((m) => m.name);
		return [e.name, e.description, ...members].join(' ');
	}

	/** The suite whose picker is open, and what it has picked. */
	let picking = $state<string | null>(null);
	let picked = $state<string[]>([]);
	let access = $state<SuiteAccess>('read');

	function openPicker(entry: CatalogEntry): void {
		picking = entry.id;
		picked = firstPicked(entry, entries);
		access = 'read';
	}

	function addPicked(entry: CatalogEntry): void {
		const members = suiteMembers(entry, entries).filter((m) => picked.includes(m.id));
		picking = null;
		onaddsuite(entry, members, access);
	}

	/**
	 * Why an entry cannot be installed right now, or null.
	 *
	 * Checked here rather than at spawn time: a missing bundled runtime is a
	 * broken install of Haruspex itself, and telling the user that up front
	 * beats an npm failure deep inside a progress bar.
	 */
	function blockedReason(entry: CatalogEntry): string | null {
		if (!runtimes) return null;
		switch (entry.acquisition.kind) {
			case 'npm':
				return runtimes.node && runtimes.npm
					? null
					: 'Needs the bundled Node runtime, which is missing from this install.';
			case 'pypi':
				return runtimes.uv ? null : 'Needs the bundled uv runtime, which is missing.';
			default:
				return null;
		}
	}

	/**
	 * Where a hosted entry's server runs, so the user sees who gets their
	 * data. A suite's members each have a host of their own under one domain
	 * (`drivemcp.googleapis.com`, …), so it names the domain.
	 */
	function hostOf(entry: CatalogEntry): string | null {
		if (entry.acquisition.kind === 'suite') {
			const first = suiteMembers(entry, entries)[0];
			const host = first ? hostOf(first) : null;
			return host ? host.split('.').slice(-2).join('.') : null;
		}
		if (entry.acquisition.kind !== 'remote') return null;
		try {
			return new URL(entry.acquisition.url).host;
		} catch {
			return null;
		}
	}

	/** "Blender 3.0+", or just "Blender" when no version is named. */
	function appWithVersion(c: NonNullable<CatalogEntry['companion']>): string {
		return c.minVersion ? `${c.app} ${c.minVersion}+` : c.app;
	}

	function percent(p: DownloadProgress): number | null {
		return p.total > 0 ? Math.round((p.downloaded / p.total) * 100) : null;
	}
</script>

<div class="controls">
	<input
		type="search"
		bind:value={query}
		placeholder="Search servers"
		aria-label="Search servers"
	/>
	<div class="chips" role="group" aria-label="Show">
		{#each KINDS as k (k.kind)}
			<button
				type="button"
				class="chip"
				class:on={filter === k.kind}
				aria-pressed={filter === k.kind}
				title={k.title}
				onclick={() => (filter = k.kind)}
			>
				{k.label}
			</button>
		{/each}
	</div>
</div>

<ul class="catalog">
	{#each shown as entry (entry.id)}
		{@const blocked = blockedReason(entry)}
		{@const setup = describeSetup(entry.setup)}
		{@const members = suiteMembers(entry, entries)}
		{@const installed =
			installedEntryIds.includes(entry.id) || members.some((m) => installedEntryIds.includes(m.id))}
		{@const host = hostOf(entry)}
		<li>
			<span class="icon" aria-hidden="true">
				<svg
					viewBox="0 0 24 24"
					width="20"
					height="20"
					fill="none"
					stroke="currentColor"
					stroke-width="2"
					stroke-linecap="round"
					stroke-linejoin="round"
				>
					<!-- eslint-disable-next-line svelte/no-at-html-tags -- static icon paths from mcpIcons.ts, no user content -->
					{@html mcpIcon(entry.icon)}
				</svg>
			</span>
			<div class="body">
				<div class="head">
					<span class="name">{entry.name}</span>
					<span class="tag {kindOf(entry)}">{tagFor(entry)}</span>
					{#if installed}<span class="tag">added</span>{/if}
				</div>
				<p class="description">{entry.description}</p>
				{#if host && members.length > 0}
					<p
						class="meta"
						title="What the assistant sends these servers' tools goes to this domain."
					>
						Runs on {host}. One sign-in for all you pick.
					</p>
				{:else if host}
					<p class="meta" title="What the assistant sends this server's tools goes to this host.">
						Runs on {host}. Sign in when you start it.
					</p>
				{/if}
				{#if entry.companion}
					<p class="companion-requirement" title="Haruspex does not install it.">
						Needs {appWithVersion(entry.companion)} installed and running.
					</p>
				{/if}
				{#if setup}<p class="meta">{setup}</p>{/if}
				{#if entry.terms}
					<p class="meta">
						{entry.terms.text}
						<a href={entry.terms.url} target="_blank" rel="noreferrer">Terms</a>
					</p>
				{/if}
				{#if entry.provenance && !entry.provenance.firstParty}
					<p class="meta">
						Community · {entry.provenance.maintainer} · {entry.provenance.license}
					</p>
				{/if}
				{#if blocked}
					<p class="blocked">{blocked}</p>
				{/if}
				{#if picking === entry.id}
					<fieldset class="picker">
						<legend>Add</legend>
						{#each members as m (m.id)}
							<label><input type="checkbox" value={m.id} bind:group={picked} /> {m.name}</label>
						{/each}
						{#if offersEditing(members)}
							<div
								class="access"
								role="radiogroup"
								aria-label="Access"
								title="Read and edit asks for wider access. Edit tools stay off, and ask first when on."
							>
								<label><input type="radio" value="read" bind:group={access} /> Read only</label>
								<label><input type="radio" value="edit" bind:group={access} /> Read and edit</label>
							</div>
						{/if}
					</fieldset>
				{/if}
				{#if installingId === entry.id}
					<p class="progress">
						{progress?.stage ?? 'Installing…'}
						{#if progress && percent(progress) !== null}· {percent(progress)}%{/if}
					</p>
				{/if}
			</div>
			<div class="action">
				{#if installingId === entry.id}
					<button type="button" onclick={oncancel}>Cancel</button>
				{:else if picking === entry.id}
					<button type="button" disabled={picked.length === 0} onclick={() => addPicked(entry)}>
						Add {picked.length}
					</button>
					<button type="button" onclick={() => (picking = null)}>Cancel</button>
				{:else}
					<button
						type="button"
						disabled={blocked !== null || installingId !== null}
						onclick={() => (members.length > 0 ? openPicker(entry) : oninstall(entry))}
					>
						{#if entry.acquisition.kind === 'selfHosted'}
							{installed ? 'Settings' : 'Set up'}
						{:else}
							{installed ? 'Add another' : 'Add'}
						{/if}
					</button>
				{/if}
			</div>
		</li>
	{:else}
		<li class="empty">No server matches. Add one by its URL with Add a remote server.</li>
	{/each}
</ul>

<style>
	.controls {
		display: flex;
		flex-direction: column;
		gap: 0.5rem;
		padding: 0.5rem 0 0.75rem;
		position: sticky;
		top: 0;
		background: var(--bg-primary);
		z-index: 1;
	}
	.controls input {
		width: 100%;
		box-sizing: border-box;
		padding: 0.4rem 0.6rem;
	}
	.chips {
		display: flex;
		flex-wrap: wrap;
		gap: 0.35rem;
	}
	.chip {
		font-size: 0.85em;
		padding: 0.15rem 0.7rem;
		border-radius: 999px;
		border: 1px solid var(--border-subtle, #292524);
		background: none;
		color: var(--text-secondary, #a8a29e);
		cursor: pointer;
	}
	.chip.on {
		border-color: var(--accent, #14b8a6);
		color: var(--accent, #14b8a6);
		background: var(--accent-soft);
	}
	/* Keeps the box one size while search and the filter narrow the list,
	   so it does not jump about the screen. */
	.catalog {
		list-style: none;
		min-height: min(60vh, 28rem);
		padding: 0;
		margin: 0;
		display: flex;
		flex-direction: column;
		gap: 0.5rem;
	}
	.catalog li {
		display: grid;
		grid-template-columns: 2.25rem minmax(0, 1fr) auto;
		gap: 0.75rem;
		align-items: start;
		padding: 0.75rem;
		border: 1px solid var(--border-subtle, #292524);
		border-radius: 10px;
	}
	.catalog li.empty {
		display: block;
		color: var(--text-secondary, #a8a29e);
		font-size: 0.9em;
	}
	.icon {
		width: 2.25rem;
		height: 2.25rem;
		border-radius: 8px;
		background: var(--bg-secondary, #1c1917);
		display: flex;
		align-items: center;
		justify-content: center;
		color: var(--text-primary);
	}
	.head {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 0.4rem;
	}
	.name {
		font-weight: 600;
	}
	.tag {
		font-size: 0.72em;
		padding: 0 0.45rem;
		border: 1px solid var(--border-subtle, #292524);
		border-radius: 999px;
		color: var(--text-secondary, #a8a29e);
		white-space: nowrap;
	}
	.tag.hosted {
		border-color: var(--accent, #14b8a6);
		color: var(--accent, #14b8a6);
	}
	.tag.app {
		border-color: var(--warning, #d97706);
		color: var(--warning, #d97706);
	}
	/* Specific enough to beat Modal's `.modal :global(p)`, which spaces every
	   paragraph 10px apart in the primary colour. */
	.catalog .body p {
		margin: 0.15rem 0 0;
		line-height: 1.45;
	}
	.description,
	.progress {
		font-size: 0.9em;
	}
	.meta,
	.companion-requirement {
		font-size: 0.85em;
	}
	.catalog .body p.meta {
		color: var(--text-secondary, #a8a29e);
	}
	.catalog .body p.companion-requirement {
		color: var(--warning, #d97706);
	}
	.catalog .body p.blocked {
		font-size: 0.9em;
		color: var(--danger, #ef4444);
	}
	.picker {
		display: flex;
		flex-wrap: wrap;
		gap: 0.25rem 0.9rem;
		margin: 0.5rem 0 0;
		padding: 0.5rem 0.6rem;
		border: 1px solid var(--border-subtle, #292524);
		border-radius: 6px;
		font-size: 0.9em;
	}
	.picker legend {
		padding: 0 0.25rem;
		color: var(--text-secondary, #a8a29e);
	}
	.picker .access {
		display: flex;
		gap: 0.9rem;
		flex-basis: 100%;
	}
	.action {
		display: flex;
		flex-direction: column;
		gap: 0.35rem;
	}
</style>
