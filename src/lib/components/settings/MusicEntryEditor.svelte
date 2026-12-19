<script lang="ts">
	/**
	 * One music model in Settings → Music generation: its name, backend,
	 * server, key and model, and a Probe that asks its own server. A
	 * llama-toolchest model is one of the server's music instances; an
	 * ace-server model is one of the synthesis models it loaded, or its own.
	 */
	import Tooltip from '#lib/components/Tooltip.svelte';
	import ApiKeyPicker from '#lib/components/settings/ApiKeyPicker.svelte';
	import EntryProbeActions from '#lib/components/settings/EntryProbeActions.svelte';
	import ServerAddress from '#lib/components/settings/ServerAddress.svelte';
	import ToolchestModels from '#lib/components/settings/ToolchestModels.svelte';
	import { EntryEditor } from '#lib/components/settings/entryEditor.svelte.ts';
	import { rememberServer } from '#lib/stores/generationServers.svelte.ts';
	import type { ModelOption, ProbeResult } from '#lib/music/backend.ts';
	import { withSavedModel } from '#lib/toolchest/kind.ts';
	import type { ToolchestInstance } from '#lib/toolchest/models.ts';
	import { inferenceToolchest } from '#lib/toolchest/detect.ts';
	import { musicBackendForEntry, musicBackendKinds } from '#lib/music/index.ts';
	import { seenMusicInstances } from '#lib/music/toolchest/backend.ts';
	import {
		MUSIC_BACKEND_LABEL,
		musicEntryById,
		renameMusicModel,
		saveMusicCaps,
		updateMusicModel
	} from '#lib/music/entries.ts';
	import type { MusicBackendKind, MusicModelEntry } from '#lib/music/types.ts';

	interface Props {
		entry: MusicModelEntry;
		onChange: () => void;
	}

	let { entry, onChange }: Props = $props();

	// svelte-ignore state_referenced_locally
	let backend = $state<MusicBackendKind>(entry.backend);
	let serverModels = $state<ModelOption[]>([]);
	let instances = $state<ToolchestInstance[]>([]);

	const TIPS: Record<MusicBackendKind, { placeholder: string; model: string; title?: string }> = {
		'llama-toolchest': {
			placeholder: 'http://host:3000',
			model:
				"The server's music instances (ACE-Step and ACE Music), listed by Probe. A stopped one starts when it is first used."
		},
		'ace-server': {
			placeholder: 'http://host:8083',
			model:
				'The synthesis models ace-server loaded, listed by Probe. Server default uses its first.',
			title: "acestep.cpp's ace-server, not a llama-toolchest in front of it."
		}
	};

	const isToolchest = $derived(backend === 'llama-toolchest');

	// svelte-ignore state_referenced_locally
	const ed = new EntryEditor<MusicModelEntry, ProbeResult>({
		initial: entry,
		current: () => musicEntryById(entry.id) ?? entry,
		update: (p) => updateMusicModel(entry.id, p),
		rename: (n) => renameMusicModel(entry.id, n),
		onChange: () => onChange(),
		canProbe: ({ url }) => !!url.trim(),
		errorResult: (detail) => ({ ok: false, detail }),
		runProbe: async (saved) => {
			const b = musicBackendForEntry(saved);
			if (!b) return null;
			const result = await b.probe();
			serverModels = result.models ?? [];
			ed.probeCount++;
			if (backend === 'llama-toolchest') instances = seenMusicInstances(saved);
			if (result.ok || serverModels.length) rememberServer(backend, ed.url, ed.keyId);
			// With one instance there is nothing to choose; ace-server's own needs no choice.
			if (isToolchest && !ed.model && serverModels.length === 1) {
				ed.model = serverModels[0].name;
				ed.patch({ model: ed.model });
				await ed.probe();
				return null;
			}
			if (result.ok) {
				saveMusicCaps(entry.id, await b.capabilities());
				onChange();
			}
			return result;
		}
	});

	const modelOptions = $derived(
		isToolchest
			? withSavedModel(ed.model, serverModels)
			: [
					{ name: '', label: 'Server default' },
					...withSavedModel(ed.model, serverModels).filter((m) => m.name)
				]
	);

	/** The chosen instance's credit, which its songs show. */
	const credit = $derived(
		isToolchest ? (instances.find((i) => i.id === ed.model)?.attribution ?? null) : null
	);

	function chooseBackend(e: Event) {
		backend = (e.currentTarget as HTMLSelectElement).value as MusicBackendKind;
		ed.model = '';
		serverModels = [];
		instances = [];
		ed.probeResult = null;
		// The inference server, when it is a toolchest, usually has the music models too.
		const found = backend === 'llama-toolchest' && !ed.url.trim() ? inferenceToolchest() : null;
		if (found) {
			ed.url = found.baseUrl;
			ed.keyId = found.apiKeyId;
		}
		if (backend === 'ace-server') ed.keyId = null;
		ed.patch({ backend, url: ed.url.trim(), keyId: ed.keyId, model: '', options: {} });
		if (ed.url.trim()) void ed.probe();
	}
</script>

<div class="fields">
	<label for="music-name-{entry.id}">Name:</label>
	<input
		id="music-name-{entry.id}"
		type="text"
		bind:value={ed.name}
		onblur={ed.saveName}
		onkeydown={(e) => e.key === 'Enter' && ed.saveName()}
		title="What the chat model calls it. Leave empty to use the model's name."
	/>

	<label for="music-backend-{entry.id}">Backend:</label>
	<select id="music-backend-{entry.id}" value={backend} onchange={chooseBackend}>
		{#each musicBackendKinds() as k (k)}
			<option value={k}>{MUSIC_BACKEND_LABEL[k]}</option>
		{/each}
	</select>

	<ServerAddress
		kind={backend}
		id="music-url-{entry.id}"
		placeholder={TIPS[backend].placeholder}
		title={TIPS[backend].title}
		keyId={ed.keyId}
		bind:value={ed.url}
		onCommit={ed.saveUrl}
		onPick={ed.pickServer}
	/>

	{#if isToolchest}
		<label for="music-key-{entry.id}">API key:</label>
		<div id="music-key-{entry.id}" title="Keys are kept in Settings → API keys.">
			<ApiKeyPicker selectedId={ed.keyId} onSelect={ed.chooseKey} />
		</div>
	{/if}

	<label for="music-model-{entry.id}">
		Model:
		<Tooltip label="About the model" text={TIPS[backend].model} />
	</label>
	<select
		id="music-model-{entry.id}"
		value={ed.model}
		onchange={ed.chooseModel}
		disabled={isToolchest && modelOptions.length === 0}
	>
		{#if isToolchest && modelOptions.length === 0}
			<option value="">Probe to list the server's models</option>
		{:else if isToolchest && !ed.model}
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

{#if credit}
	<p class="help">
		Its songs show
		<a href={credit.url} target="_blank" rel="noopener noreferrer">{credit.text}</a>, as its licence
		asks.
	</p>
{/if}

{#if isToolchest && ed.probeCount > 0 && instances.length > 0}
	<ToolchestModels kind="music" {instances} baseUrl={ed.url.trim()} />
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
