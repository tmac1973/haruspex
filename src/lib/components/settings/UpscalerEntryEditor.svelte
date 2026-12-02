<script lang="ts">
	/**
	 * One upscaler in Settings → Image generation or Settings → Video generation →
	 * Upscalers: its name, llama-toolchest server, key and upscaler instance,
	 * and a Probe that asks the server.
	 */
	import Tooltip from '#lib/components/Tooltip.svelte';
	import ApiKeyPicker from '#lib/components/settings/ApiKeyPicker.svelte';
	import EntryProbeActions from '#lib/components/settings/EntryProbeActions.svelte';
	import ServerAddress from '#lib/components/settings/ServerAddress.svelte';
	import { EntryEditor } from '#lib/components/settings/entryEditor.svelte.ts';
	import { rememberServer } from '#lib/stores/generationServers.svelte.ts';
	import { withSavedModel } from '#lib/toolchest/kind.ts';
	import { renameUpscaler, updateUpscaler, upscalerById } from '#lib/upscale/entries.ts';
	import { probeUpscaler, type UpscalerProbe } from '#lib/upscale/toolchest.ts';
	import type { UpscalerEntry, UpscalerKind } from '#lib/upscale/types.ts';

	interface Props {
		kind: UpscalerKind;
		entry: UpscalerEntry;
		onChange: () => void;
	}

	let { kind, entry, onChange }: Props = $props();

	const TIP: Record<UpscalerKind, string> = {
		image: "The server's picture upscalers (Real-ESRGAN), listed by Probe.",
		video: "The server's video upscalers (RelayVSR, SeedVR2), listed by Probe."
	};

	// Opened once per entry: the parent keys this component by its id.
	// svelte-ignore state_referenced_locally
	const ed = new EntryEditor<UpscalerEntry, UpscalerProbe>({
		initial: entry,
		current: () => upscalerById(kind, entry.id) ?? entry,
		update: (p) => updateUpscaler(kind, entry.id, p),
		rename: (n) => renameUpscaler(kind, entry.id, n),
		onChange: () => onChange(),
		canProbe: ({ url }) => !!url.trim(),
		errorResult: (detail) => ({ ok: false, detail, models: [] }),
		runProbe: async (saved) => {
			const result = await probeUpscaler(kind, saved);
			if (result.ok || result.models?.length) {
				rememberServer('llama-toolchest', ed.url, ed.keyId);
			}
			// With one upscaler there is nothing to choose.
			if (!ed.model && result.models?.length === 1) {
				ed.model = result.models[0].name;
				ed.patch({ model: ed.model });
				await ed.probe();
				return null;
			}
			onChange();
			return result;
		}
	});

	const modelOptions = $derived(withSavedModel(ed.model, ed.probeResult?.models ?? []));
	const idBase = $derived(`${kind}-upscaler-${entry.id}`);
</script>

<div class="fields">
	<label for="{idBase}-name">Name:</label>
	<input
		id="{idBase}-name"
		type="text"
		bind:value={ed.name}
		onblur={ed.saveName}
		onkeydown={(e) => e.key === 'Enter' && ed.saveName()}
		title="What the chat model calls it. Leave empty to use the upscaler's name."
	/>

	<ServerAddress
		kind="llama-toolchest"
		id="{idBase}-url"
		placeholder="http://host:3000"
		keyId={ed.keyId}
		bind:value={ed.url}
		onCommit={ed.saveUrl}
		onPick={ed.pickServer}
	/>

	<label for="{idBase}-key">API key:</label>
	<div id="{idBase}-key" title="Keys are kept in Settings → API keys.">
		<ApiKeyPicker selectedId={ed.keyId} onSelect={ed.chooseKey} />
	</div>

	<label for="{idBase}-model">
		Upscaler:
		<Tooltip label="About the upscaler" text={TIP[kind]} />
	</label>
	<select
		id="{idBase}-model"
		value={ed.model}
		onchange={ed.chooseModel}
		disabled={modelOptions.length === 0}
	>
		{#if modelOptions.length === 0}
			<option value="">Probe to list the server's upscalers</option>
		{:else if !ed.model}
			<option value="" disabled>Choose an upscaler</option>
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
