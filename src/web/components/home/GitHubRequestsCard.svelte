<script lang="ts">
	/** GitHub requests: the /haruspex comments the job has seen, and each one's state. */
	import type { HomeCardPayload } from '#lib/engine/types.ts';
	import { lastActive } from '#lib/code/sessionList.ts';
	import { rowLink } from '#lib/home/githubRequests.ts';
	import JobStatus from './JobStatus.svelte';

	let { payload }: { payload: Extract<HomeCardPayload, { type: 'github_requests' }> } = $props();
</script>

{#if payload.setup}
	<p class="muted">{payload.setup}</p>
{/if}
<JobStatus state={payload} doing="Checking for requests…" />
{#if payload.requests && payload.requests.length > 0}
	<ul>
		{#each payload.requests as r (r.id)}
			<li>
				<a class="name" href={rowLink(r)} target="_blank" rel="noopener noreferrer">
					{r.repo}#{r.issue} · {r.verb}
				</a>
				<div class="detail">
					{r.state}{r.reason ? ` · ${r.reason}` : ''} · {lastActive(r.at)}
				</div>
			</li>
		{/each}
	</ul>
{:else if payload.requests}
	<p class="muted">No requests yet.</p>
{/if}
