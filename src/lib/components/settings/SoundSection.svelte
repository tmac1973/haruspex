<script lang="ts">
	/**
	 * Settings → Sound effects: the sound models `generate_sound` uses, in the
	 * order it tries them. Rust runs the tool from the same list
	 * (`host_tools::media::sound`).
	 */
	import GenerationModelList from '#lib/components/settings/GenerationModelList.svelte';
	import SoundEntryEditor from '#lib/components/settings/SoundEntryEditor.svelte';
	import {
		SOUND_BACKEND_LABEL,
		addSoundModel,
		allSoundEntries,
		moveSoundModel,
		probeSoundEntry,
		removeSoundModel,
		saveSoundCaps,
		setSoundModelEnabled,
		soundCapabilityLine
	} from '#lib/sound/entries.ts';
	import type { SoundModelEntry } from '#lib/sound/types.ts';
	import { toolchestHint } from '#lib/toolchest/detect.ts';
	import { ModelList } from '#lib/components/settings/modelList.svelte.ts';

	const list = new ModelList<SoundModelEntry>({
		all: allSoundEntries,
		label: (e) => SOUND_BACKEND_LABEL[e.backend],
		// The inference server, when it is a toolchest, usually has the sound models too.
		add: (found) =>
			found ? addSoundModel({ url: found.baseUrl, keyId: found.apiKeyId }) : addSoundModel(),
		probe: async (e) => {
			const probed = await probeSoundEntry(e);
			if (probed.caps) saveSoundCaps(e.id, probed.caps);
			return probed.result;
		},
		remove: (e) => removeSoundModel(e.id)
	});
	const { refresh, place, add, check, remove } = list;

	/** "llama-toolchest on host has sound models", while there are none here. */
	let hint = $state<{ host: string; count: number } | null>(null);
	void toolchestHint('sound').then((h) => (hint = h));

	function capsLine(e: SoundModelEntry) {
		const text = e.caps ? soundCapabilityLine(e.caps) : null;
		return text ? { text } : null;
	}
</script>

<section class="settings-section">
	<h2>Sound models</h2>
	<p
		class="help"
		title="A model whose server doesn't answer is passed over for the next. The chat model can also name one."
	>
		Sound effects use the first model in this list that answers.
	</p>
	{#if list.entries.length === 0}
		<p class="help">None yet; sound effects are off until you add one.</p>
		{#if hint}
			<p class="help">llama-toolchest on {hint.host} has sound models.</p>
		{/if}
	{/if}

	<GenerationModelList
		entries={list.entries}
		{place}
		{capsLine}
		onMove={(id, delta) => (moveSoundModel(id, delta), refresh())}
		onEnable={(e, on) => (setSoundModelEnabled(e.id, on), refresh())}
		onRemove={remove}
		{check}
		bind:openId={list.openId}
	>
		{#snippet editor(e: SoundModelEntry)}
			<SoundEntryEditor entry={e} onChange={refresh} />
		{/snippet}
	</GenerationModelList>

	<div class="actions">
		<button onclick={add}>Add model</button>
	</div>
</section>

<style>
	.actions {
		display: flex;
		align-items: center;
		gap: 10px;
		flex-wrap: wrap;
		margin-top: 6px;
	}
</style>
