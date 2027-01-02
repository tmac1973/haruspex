<script lang="ts">
	/**
	 * One model in Settings → 3D generation: its name, server, key and model
	 * (one of the server's 3D or rigging instances), and a Probe that asks the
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
	import { model3dStores, probeModel3dEntry } from '#lib/model3d/entries.ts';
	import type { Model3dEntry, Model3dKind } from '#lib/model3d/types.ts';

	interface Props {
		kind: Model3dKind;
		entry: Model3dEntry;
		onChange: () => void;
	}

	let { kind, entry, onChange }: Props = $props();

	const ABOUT: Record<Model3dKind, string> = {
		'3d': "The server's 3D instances, such as TRELLIS.2, listed by Probe. A stopped one starts when it is first used.",
		rig: "The server's rigging instances, such as SkinTokens, listed by Probe. A stopped one starts when it is first used."
	};

	// svelte-ignore state_referenced_locally
	const store = model3dStores[kind];
	let serverModels = $state<ModelOption[]>([]);
	let instances = $state<ToolchestInstance[]>([]);

	// svelte-ignore state_referenced_locally
	const ed = new EntryEditor<Model3dEntry, ProbeResult>({
		initial: entry,
		current: () => store.byId(entry.id) ?? entry,
		update: (p) => store.update(entry.id, p),
		rename: (n) => store.rename(entry.id, n),
		onChange: () => onChange(),
		canProbe: ({ url }) => !!url.trim(),
		errorResult: (detail) => ({ ok: false, detail }),
		runProbe: async (saved) => {
			const probed = await probeModel3dEntry(kind, saved);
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
				store.saveCaps(entry.id, probed.caps);
				onChange();
			}
			return probed.result;
		}
	});

	const modelOptions = $derived(withSavedModel(ed.model, serverModels));
	const id = $derived(`model3d-${entry.id}`);
</script>

<div class="fields">
	<label for="{id}-name">Name:</label>
	<input
		id="{id}-name"
		type="text"
		bind:value={ed.name}
		onblur={ed.saveName}
		onkeydown={(e) => e.key === 'Enter' && ed.saveName()}
		title="What the chat model calls it. Leave empty to use the model's name."
	/>

	<ServerAddress
		kind="llama-toolchest"
		id="{id}-url"
		placeholder="http://host:3000"
		keyId={ed.keyId}
		bind:value={ed.url}
		onCommit={ed.saveUrl}
		onPick={ed.pickServer}
	/>

	<label for="{id}-key">API key:</label>
	<div id="{id}-key" title="Keys are kept in Settings → API keys.">
		<ApiKeyPicker selectedId={ed.keyId} onSelect={ed.chooseKey} />
	</div>

	<label for="{id}-model">
		Model:
		<Tooltip label="About the model" text={ABOUT[kind]} />
	</label>
	<select
		id="{id}-model"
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
	<ToolchestModels {kind} {instances} baseUrl={ed.url.trim()} />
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
