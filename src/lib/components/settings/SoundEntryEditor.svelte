<script lang="ts">
	/**
	 * One sound model in Settings → Sound effects: its name, server, key and
	 * model (one of the server's sound instances), and a Probe that asks the
	 * server.
	 */
	import Tooltip from '#lib/components/Tooltip.svelte';
	import ApiKeyPicker from '#lib/components/settings/ApiKeyPicker.svelte';
	import EntryProbeActions from '#lib/components/settings/EntryProbeActions.svelte';
	import ServerAddress from '#lib/components/settings/ServerAddress.svelte';
	import ToolchestModels from '#lib/components/settings/ToolchestModels.svelte';
	import { EntryEditor } from '#lib/components/settings/entryEditor.svelte.ts';
	import { rememberServer } from '#lib/stores/generationServers.svelte.ts';
	import type { ModelOption, ProbeResult } from '#lib/image/backend.ts';
	import { withSavedModel } from '#lib/toolchest/kind.ts';
	import type { ToolchestInstance } from '#lib/toolchest/models.ts';
	import {
		probeSoundEntry,
		renameSoundModel,
		saveSoundCaps,
		soundEntryById,
		updateSoundModel
	} from '#lib/sound/entries.ts';
	import type { SoundModelEntry } from '#lib/sound/types.ts';

	interface Props {
		entry: SoundModelEntry;
		onChange: () => void;
	}

	let { entry, onChange }: Props = $props();

	let serverModels = $state<ModelOption[]>([]);
	let instances = $state<ToolchestInstance[]>([]);

	// svelte-ignore state_referenced_locally
	const ed = new EntryEditor<SoundModelEntry, ProbeResult>({
		initial: entry,
		current: () => soundEntryById(entry.id) ?? entry,
		update: (p) => updateSoundModel(entry.id, p),
		rename: (n) => renameSoundModel(entry.id, n),
		onChange: () => onChange(),
		canProbe: ({ url }) => !!url.trim(),
		errorResult: (detail) => ({ ok: false, detail }),
		runProbe: async (saved) => {
			const probed = await probeSoundEntry(saved);
			serverModels = probed.result.models ?? [];
			instances = probed.instances;
			ed.probeCount++;
			if (probed.result.ok || serverModels.length) {
				rememberServer('llama-toolchest', ed.url, ed.keyId);
			}
			// With one instance there is nothing to choose.
			if (!ed.model && serverModels.length === 1) {
				ed.model = serverModels[0].name;
				ed.patch({ model: ed.model });
				await ed.probe();
				return null;
			}
			if (probed.caps) {
				saveSoundCaps(entry.id, probed.caps);
				onChange();
			}
			return probed.result;
		}
	});

	const modelOptions = $derived(withSavedModel(ed.model, serverModels));
</script>

<div class="fields">
	<label for="sound-name-{entry.id}">Name:</label>
	<input
		id="sound-name-{entry.id}"
		type="text"
		bind:value={ed.name}
		onblur={ed.saveName}
		onkeydown={(e) => e.key === 'Enter' && ed.saveName()}
		title="What the chat model calls it. Leave empty to use the model's name."
	/>

	<ServerAddress
		kind="llama-toolchest"
		id="sound-url-{entry.id}"
		placeholder="http://host:3000"
		keyId={ed.keyId}
		bind:value={ed.url}
		onCommit={ed.saveUrl}
		onPick={ed.pickServer}
	/>

	<label for="sound-key-{entry.id}">API key:</label>
	<div id="sound-key-{entry.id}" title="Keys are kept in Settings → API keys.">
		<ApiKeyPicker selectedId={ed.keyId} onSelect={ed.chooseKey} />
	</div>

	<label for="sound-model-{entry.id}">
		Model:
		<Tooltip
			label="About the model"
			text="The server's sound-effect instances, such as MOSS-SoundEffect or Stable Audio 3, listed by Probe. A stopped one starts when it is first used."
		/>
	</label>
	<select
		id="sound-model-{entry.id}"
		value={ed.model}
		onchange={ed.chooseModel}
		disabled={modelOptions.length === 0}
	>
		{#if modelOptions.length === 0}
			<option value="">Probe to list the server's models</option>
		{:else if !ed.model}
			<option value="" disabled>Choose a model</option>
		{/if}
		{#each modelOptions as m (m.name)}
			<option value={m.name}>{m.label}</option>
		{/each}
	</select>
</div>

<EntryProbeActions
	probing={ed.probing}
	disabled={!ed.url.trim()}
	result={ed.probeResult}
	onProbe={ed.probe}
/>

{#if ed.probeCount > 0 && instances.length > 0}
	<ToolchestModels kind="sound" {instances} baseUrl={ed.url.trim()} />
{/if}

<style>
	.fields {
		display: grid;
		grid-template-columns: max-content minmax(0, 1fr);
		align-items: center;
		gap: 8px 12px;
	}

	.fields select,
	.fields input {
		width: 100%;
		min-width: 0;
	}
</style>
