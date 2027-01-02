<script lang="ts">
	/** One of the two lists in Settings → 3D generation. */
	import GenerationModelList from '#lib/components/settings/GenerationModelList.svelte';
	import Model3dEntryEditor from '#lib/components/settings/Model3dEntryEditor.svelte';
	import { ModelList } from '#lib/components/settings/modelList.svelte.ts';
	import {
		MODEL3D_BACKEND_LABEL,
		model3dCapabilityLine,
		model3dStores,
		probeModel3dEntry
	} from '#lib/model3d/entries.ts';
	import type { Model3dEntry, Model3dKind } from '#lib/model3d/types.ts';
	import { toolchestHint } from '#lib/toolchest/detect.ts';

	interface Props {
		kind: Model3dKind;
		title: string;
		help: string;
		/** What the list says while it is empty. */
		none: string;
	}

	let { kind, title, help, none }: Props = $props();

	// The kind never changes: each list is its own component.
	// svelte-ignore state_referenced_locally
	const store = model3dStores[kind];
	const list = new ModelList<Model3dEntry>({
		all: () => store.all(),
		label: (e) => MODEL3D_BACKEND_LABEL[e.backend],
		add: (found) =>
			store.add('llama-toolchest', found ? { url: found.baseUrl, keyId: found.apiKeyId } : {}),
		probe: async (e) => {
			const probed = await probeModel3dEntry(kind, e);
			if (probed.caps) store.saveCaps(e.id, probed.caps);
			return probed.result;
		},
		remove: (e) => store.remove(e.id)
	});
	const { refresh, place, add, check, remove } = list;

	/** The inference toolchest's host, when it has such models and there are none here. */
	let hint = $state<string | null>(null);
	// svelte-ignore state_referenced_locally
	void toolchestHint(kind).then((h) => (hint = h?.host ?? null));

	function capsLine(e: Model3dEntry) {
		const text = e.caps ? model3dCapabilityLine(e.caps) : null;
		return text ? { text } : null;
	}
</script>

<section class="settings-section">
	<h2>{title}</h2>
	<p class="help" title="A model whose server doesn't answer is passed over for the next.">
		{help}
	</p>
	{#if list.entries.length === 0}
		<p class="help">{none}</p>
		{#if hint}
			<p class="help">llama-toolchest on {hint} has one.</p>
		{/if}
	{/if}

	<GenerationModelList
		entries={list.entries}
		{place}
		{capsLine}
		onMove={(id, delta) => (store.move(id, delta), refresh())}
		onEnable={(e, on) => (store.setEnabled(e.id, on), refresh())}
		onRemove={remove}
		{check}
		bind:openId={list.openId}
	>
		{#snippet editor(e: Model3dEntry)}
			<Model3dEntryEditor {kind} entry={e} onChange={refresh} />
		{/snippet}
	</GenerationModelList>

	<div class="actions">
		<button onclick={add} aria-label={`Add to ${title}`}>Add model</button>
	</div>
</section>

<style>
	.actions {
		display: flex;
		margin-top: 6px;
	}
</style>
