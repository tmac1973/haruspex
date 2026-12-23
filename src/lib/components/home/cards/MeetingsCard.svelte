<script lang="ts">
	/** Home's Upcoming meetings card: the next few hours of the user's calendars. */
	import type { HomeCard } from '#lib/ipc/gen/HomeCard.ts';
	import {
		DEFAULT_MEETING_HOURS,
		groupMeetings,
		type Meeting,
		type MeetingsResult
	} from '#lib/home/meetings.ts';
	import { getCardError } from '#lib/home/fetchedCardState.svelte.ts';
	import { openInBrowser } from '#lib/utils/openInBrowser.ts';
	import { askAbout } from '#lib/home/askAbout.ts';
	import ItemActions from '#lib/components/home/ItemActions.svelte';

	let { card }: { card: HomeCard } = $props();

	const result = $derived.by((): MeetingsResult | null => {
		try {
			return card.last_result ? (JSON.parse(card.last_result) as MeetingsResult) : null;
		} catch {
			return null;
		}
	});
	const hours = $derived.by(() => {
		try {
			return (JSON.parse(card.config) as { hours?: number }).hours ?? DEFAULT_MEETING_HOURS;
		} catch {
			return DEFAULT_MEETING_HOURS;
		}
	});
	const error = $derived(getCardError(card.id));

	// Meetings start and end while the card is open, and a reading that can't
	// be renewed stays on it.
	let now = $state(new Date());
	$effect(() => {
		const timer = setInterval(() => (now = new Date()), 60_000);
		return () => clearInterval(timer);
	});

	/** One invitation has the same UID in every calendar that holds it, so
	 *  repeats are numbered to keep each row's key its own. */
	function keyed(events: Meeting[]): { key: string; m: Meeting }[] {
		const seen: Record<string, number> = {};
		return events.map((m) => {
			const id = JSON.stringify([m.accountId, m.uid, m.start]);
			seen[id] = (seen[id] ?? 0) + 1;
			return { key: `${id}${seen[id]}`, m };
		});
	}

	const groups = $derived(
		groupMeetings(result?.events ?? [], now).map((g) => ({ ...g, events: keyed(g.events) }))
	);

	function time(m: Meeting): string {
		if (m.allDay) return 'All day';
		const fmt = (s: string) =>
			new Date(s).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
		return `${fmt(m.start)}–${fmt(m.end)}`;
	}
</script>

{#if error}
	<p class="error" title={error}>{error}</p>
{/if}
{#if result}
	{#each result.problems as problem, i (i)}
		<p class="error" title={problem}>{problem}</p>
	{/each}
	{#if groups.length === 0 && !error}
		<p class="muted">Nothing in the next {hours} hours.</p>
	{/if}
	{#each groups as group (group.name)}
		<h4>{group.name}</h4>
		<ul>
			{#each group.events as { key, m } (key)}
				<li>
					<div class="text">
						<span class="title">{m.summary || '(no title)'}</span>
						<span class="when" class:now={group.name === 'Now'}>
							{time(m)}{m.location && !m.joinUrl ? ` · ${m.location}` : ''}
						</span>
					</div>
					{#if m.joinUrl}
						<button class="join" onclick={() => void openInBrowser(m.joinUrl!)} title={m.joinUrl}>
							Join
						</button>
					{/if}
					<ItemActions
						label={m.summary}
						actions={[
							{
								label: 'Ask about this',
								run: () => askAbout('Upcoming meetings', { kind: 'meeting', item: m })
							}
						]}
					/>
				</li>
			{/each}
		</ul>
	{/each}
{:else if !error}
	<p class="muted">Reading your calendar…</p>
{/if}

<style>
	ul {
		list-style: none;
		margin: 0;
		padding: 0;
	}

	h4 {
		margin: 8px 0 4px;
		font-size: 0.75rem;
		font-weight: 600;
		color: var(--text-secondary);
		text-transform: uppercase;
		letter-spacing: 0.03em;
	}

	li {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
		padding: 3px 0;
	}

	.text {
		display: flex;
		flex-direction: column;
		min-width: 0;
	}

	.title,
	.when {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.when,
	.muted {
		color: var(--text-secondary);
	}

	.when {
		font-size: 0.78rem;
	}

	.when.now {
		color: var(--accent);
	}

	.join {
		flex-shrink: 0;
		padding: 3px 10px;
		border: 1px solid var(--accent);
		border-radius: 6px;
		background: var(--accent);
		color: var(--accent-contrast);
		cursor: pointer;
		font-size: 0.78rem;
	}

	.muted,
	.error {
		margin: 4px 0;
	}

	.error {
		color: var(--error-text);
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
</style>
