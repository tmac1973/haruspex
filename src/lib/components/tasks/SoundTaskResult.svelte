<script lang="ts">
	/**
	 * What a finished background sound effect made, under its task card: each
	 * take in the player answers use.
	 */
	import AudioPlayer from '#lib/components/AudioPlayer.svelte';
	import { audioSrc } from '#lib/audio/url.ts';
	import type { SoundTaskResult } from '#lib/sound/types.ts';
	import type { BackgroundTask } from '#lib/tasks/types.ts';

	let { task }: { task: BackgroundTask } = $props();

	const result = $derived(task.result as SoundTaskResult);
</script>

{#each result.takes ?? [] as take (take.hash)}
	{@const src = audioSrc(take.hash)}
	{#if src}
		<AudioPlayer {src} title={take.title} />
	{/if}
{/each}
{#if result.servedBy}
	<p class="detail">{result.servedBy}</p>
{/if}

<style>
	.detail {
		margin: 0;
		font-size: 0.85em;
		color: var(--text-muted, #888);
	}
</style>
