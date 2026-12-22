<script lang="ts">
	/**
	 * Settings → Video generation: the video models `generate_video` and
	 * video-sequence jobs use, in the order they try them
	 * (`#lib/videogen/route.ts`). One row's editor is open at a time.
	 */
	import GenerationModelList from '#lib/components/settings/GenerationModelList.svelte';
	import GenerationSpendLine from '#lib/components/settings/GenerationSpendLine.svelte';
	import UpscalerSection from '#lib/components/settings/UpscalerSection.svelte';
	import VideoEntryEditor from '#lib/components/settings/VideoEntryEditor.svelte';
	import { toolchestHint } from '#lib/toolchest/detect.ts';
	import { ModelList, probeAndSave } from '#lib/components/settings/modelList.svelte.ts';
	import {
		VIDEO_BACKEND_LABEL,
		addVideoModel,
		allVideoEntries,
		moveVideoModel,
		removeVideoModel,
		saveVideoCaps,
		setVideoModelEnabled
	} from '#lib/videogen/entries.ts';
	import { videoCapabilityLine } from '#lib/videogen/capabilityLine.ts';
	import { videoBackendForEntry, videoBackendKinds } from '#lib/videogen/index.ts';
	import { invalidateTypeAvailability } from '#lib/agent/jobs/types/availability.svelte.ts';
	import type { VideoModelEntry } from '#lib/videogen/types.ts';

	const list = new ModelList<VideoModelEntry>({
		all: allVideoEntries,
		label: (e) => VIDEO_BACKEND_LABEL[e.backend],
		onServer: (e) => e.backend !== 'openrouter',
		// The inference server, when it is a toolchest, usually has the video models too.
		add: (found) =>
			found
				? addVideoModel('llama-toolchest', { url: found.baseUrl, keyId: found.apiKeyId })
				: addVideoModel(videoBackendKinds().includes('comfyui') ? 'comfyui' : 'llama-toolchest'),
		probe: (e) =>
			probeAndSave(videoBackendForEntry(e), VIDEO_BACKEND_LABEL[e.backend], (caps) =>
				saveVideoCaps(e.id, caps)
			),
		remove: (e) => removeVideoModel(e.id),
		jobTypes: true
	});
	const { refresh, place, add, check, remove } = list;

	/** "llama-toolchest on host has video models", while there are none here. */
	let hint = $state<{ host: string; count: number } | null>(null);
	void toolchestHint('video').then((h) => (hint = h));
</script>

<section class="settings-section">
	<h2>Video models</h2>
	<p
		class="help"
		title="A model that doesn't answer is passed over for the next one that can make the clip. The chat model can also name one."
	>
		Video generation uses the first model in this list that can make the clip.
	</p>
	{#if list.entries.length === 0}
		<p class="help">None yet; video generation is off until you add one.</p>
		{#if hint}
			<p class="help">llama-toolchest on {hint.host} has video models.</p>
		{/if}
	{/if}

	<GenerationModelList
		entries={list.entries}
		{place}
		capsLine={(e) => (e.caps ? videoCapabilityLine(e.caps) : null)}
		onMove={(id, delta) => (moveVideoModel(id, delta), refresh())}
		onEnable={(e, on) => (setVideoModelEnabled(e.id, on), refresh(), invalidateTypeAvailability())}
		onRemove={remove}
		{check}
		bind:openId={list.openId}
	>
		{#snippet editor(e: VideoModelEntry)}
			<VideoEntryEditor entry={e} onChange={refresh} />
		{/snippet}
	</GenerationModelList>

	<div class="actions">
		<button onclick={add}>Add model</button>
	</div>
	<GenerationSpendLine paid={list.entries.some((e) => e.backend === 'openrouter')} />
</section>

<UpscalerSection kind="video" />

<style>
	.actions {
		display: flex;
		align-items: center;
		gap: 10px;
		margin-top: 8px;
	}
</style>
