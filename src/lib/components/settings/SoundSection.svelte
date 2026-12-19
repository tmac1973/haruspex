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
	import type { ProbeLike } from '#lib/generation/checkAll.ts';
	import { hostOf } from '#lib/toolchest/client.ts';
	import { inferenceToolchest, toolchestHint } from '#lib/toolchest/detect.ts';

	let entries = $state<SoundModelEntry[]>(allSoundEntries());
	const refresh = () => (entries = allSoundEntries());
	let openId = $state<string | null>(null);

	/** "llama-toolchest on host has sound models", while there are none here. */
	let hint = $state<{ host: string; count: number } | null>(null);
	void toolchestHint('sound').then((h) => (hint = h));

	function place(e: SoundModelEntry): string {
		const host = e.url.trim() ? hostOf(e.url) : 'no address';
		return `${SOUND_BACKEND_LABEL[e.backend]} on ${host}`;
	}

	function add() {
		// The inference server, when it is a toolchest, usually has the sound models too.
		const found = inferenceToolchest();
		openId = found ? addSoundModel({ url: found.baseUrl, keyId: found.apiKeyId }) : addSoundModel();
		refresh();
	}

	/** One row for Check all: probe it, and keep what it makes when it answers. */
	async function check(e: SoundModelEntry): Promise<ProbeLike> {
		const probed = await probeSoundEntry(e);
		if (probed.caps) {
			saveSoundCaps(e.id, probed.caps);
			refresh();
		}
		return probed.result;
	}

	function remove(e: SoundModelEntry) {
		removeSoundModel(e.id);
		refresh();
		if (openId === e.id) openId = null;
	}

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
	{#if entries.length === 0}
		<p class="help">None yet; sound effects are off until you add one.</p>
		{#if hint}
			<p class="help">llama-toolchest on {hint.host} has sound models.</p>
		{/if}
	{/if}

	<GenerationModelList
		{entries}
		{place}
		{capsLine}
		onMove={(id, delta) => (moveSoundModel(id, delta), refresh())}
		onEnable={(e, on) => (setSoundModelEnabled(e.id, on), refresh())}
		onRemove={remove}
		{check}
		bind:openId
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
