<script lang="ts">
	/**
	 * One video model in Settings → Video generation: its name, backend,
	 * server, key and model, a Probe that asks its own server, and the
	 * server's video instances. An OpenRouter model has no server address, and
	 * has a resolution and a limit on what one clip may cost instead.
	 */
	import Tooltip from '#lib/components/Tooltip.svelte';
	import ApiKeyPicker from '#lib/components/settings/ApiKeyPicker.svelte';
	import ComfyModels from '#lib/components/settings/ComfyModels.svelte';
	import EntryProbeActions from '#lib/components/settings/EntryProbeActions.svelte';
	import ServerAddress from '#lib/components/settings/ServerAddress.svelte';
	import ToolchestModels from '#lib/components/settings/ToolchestModels.svelte';
	import { EntryEditor } from '#lib/components/settings/entryEditor.svelte.ts';
	import { rememberServer } from '#lib/stores/generationServers.svelte.ts';
	import type { ModelOption, ProbeResult } from '#lib/image/backend.ts';
	import { withSavedModel } from '#lib/toolchest/kind.ts';
	import type { ToolchestInstance } from '#lib/toolchest/models.ts';
	import { videoBackendForEntry, videoBackendKinds } from '#lib/videogen/index.ts';
	import { seenToolchestVideoInstances } from '#lib/videogen/toolchest/backend.ts';
	import { DEFAULT_MAX_CLIP_USD, modelTiers } from '#lib/videogen/openrouter/backend.ts';
	import { inferenceOpenRouterKeyId } from '#lib/image/openrouter/backend.ts';
	import {
		VIDEO_BACKEND_LABEL,
		renameVideoModel,
		saveVideoCaps,
		updateVideoModel,
		videoEntryApiKey,
		videoEntryById
	} from '#lib/videogen/entries.ts';
	import type { VideoBackendKind, VideoModelEntry } from '#lib/videogen/types.ts';

	interface Props {
		entry: VideoModelEntry;
		onChange: () => void;
	}

	let { entry, onChange }: Props = $props();

	// Local copies the inputs bind to; saved on commit, not on every key.
	// svelte-ignore state_referenced_locally
	let backend = $state<VideoBackendKind>(entry.backend);
	// svelte-ignore state_referenced_locally
	let resolution = $state(entry.options.resolution ?? '');
	// svelte-ignore state_referenced_locally
	let maxClipUsd = $state(entry.options.maxClipUsd ?? String(DEFAULT_MAX_CLIP_USD));
	/** The chosen OpenRouter model's resolutions, read after each probe. */
	let tiers = $state<string[]>([]);

	let serverModels = $state<ModelOption[]>([]);
	let instances = $state<ToolchestInstance[]>([]);
	/** The key ComfyUI's install card sends, read once per probe. */
	let apiKey = $state('');

	type ServerKind = Exclude<VideoBackendKind, 'openrouter'>;

	const SERVER_TIPS: Record<ServerKind, { placeholder: string; model: string }> = {
		'llama-toolchest': {
			placeholder: 'http://host:3000',
			model:
				"The server's video instances, listed by Probe. A stopped one starts when it is first used."
		},
		comfyui: {
			placeholder: 'http://host:8188',
			model: "The video models in the server's diffusion_models folder that Haruspex can run."
		}
	};

	const OPENROUTER_MODEL_TIP =
		"OpenRouter's video models, listed by Probe. Each makes clips of set lengths; a clip is made at the nearest one.";

	const isOpenRouter = $derived(backend === 'openrouter');
	/** A server the user keeps, with an address; not OpenRouter. */
	const serverKind = $derived<ServerKind | null>(backend === 'openrouter' ? null : backend);

	// svelte-ignore state_referenced_locally
	const ed = new EntryEditor<VideoModelEntry, ProbeResult>({
		initial: entry,
		current: () => videoEntryById(entry.id) ?? entry,
		update: (p) => updateVideoModel(entry.id, p),
		rename: (n) => renameVideoModel(entry.id, n),
		onChange: () => onChange(),
		canProbe: ({ url }) => !!url.trim() || isOpenRouter,
		errorResult: (detail) => ({ ok: false, detail }),
		runProbe: async (saved) => {
			const b = videoBackendForEntry(saved);
			if (!b) return null;
			apiKey = await videoEntryApiKey(saved);
			const result = await b.probe();
			serverModels = result.models ?? (b.models ? await b.models().catch(() => []) : []);
			ed.probeCount++;
			if (backend === 'llama-toolchest') instances = seenToolchestVideoInstances(saved);
			if (backend === 'openrouter') tiers = ed.model ? await modelTiers(ed.model) : [];
			if (serverKind && (result.ok || serverModels.length)) {
				rememberServer(serverKind, ed.url, ed.keyId);
			}
			// With one model there is nothing to choose.
			if (!ed.model && serverModels.length === 1) {
				ed.model = serverModels[0].name;
				ed.patch({ model: ed.model });
				await ed.probe();
				return null;
			}
			if (result.ok) {
				saveVideoCaps(entry.id, await b.capabilities());
				onChange();
			}
			return result;
		}
	});

	const modelOptions = $derived(withSavedModel(ed.model, serverModels));

	function chooseBackend(e: Event) {
		backend = (e.currentTarget as HTMLSelectElement).value as VideoBackendKind;
		ed.model = '';
		serverModels = [];
		instances = [];
		ed.probeResult = null;
		tiers = [];
		resolution = '';
		maxClipUsd = String(DEFAULT_MAX_CLIP_USD);
		// The key Settings → Inference uses for OpenRouter, when there is one.
		if (backend === 'openrouter') ed.keyId = inferenceOpenRouterKeyId() ?? ed.keyId;
		ed.patch({ backend, keyId: ed.keyId, model: '', options: {} });
		if (ed.url.trim() || backend === 'openrouter') void ed.probe();
	}

	/** Save the resolution and the per-clip limit; a new resolution changes what the model makes. */
	function saveOpenRouterOptions() {
		const limit = maxClipUsd.trim();
		ed.patch({ options: { resolution, maxClipUsd: limit } });
		void ed.probe();
	}

	const chosen = $derived(instances.find((i) => i.id === ed.model));
</script>

<div class="fields">
	<label for="video-name-{entry.id}">Name:</label>
	<input
		id="video-name-{entry.id}"
		type="text"
		bind:value={ed.name}
		onblur={ed.saveName}
		onkeydown={(e) => e.key === 'Enter' && ed.saveName()}
		title="What the chat model calls it. Leave empty to use the model's name."
	/>

	<label for="video-backend-{entry.id}">Backend:</label>
	<select id="video-backend-{entry.id}" value={backend} onchange={chooseBackend}>
		{#each videoBackendKinds() as k (k)}
			<option value={k}>{VIDEO_BACKEND_LABEL[k]}</option>
		{/each}
	</select>

	{#if serverKind}
		<ServerAddress
			kind={serverKind}
			id="video-url-{entry.id}"
			placeholder={SERVER_TIPS[serverKind].placeholder}
			keyId={ed.keyId}
			bind:value={ed.url}
			onCommit={ed.saveUrl}
			onPick={ed.pickServer}
		/>
	{/if}

	<label for="video-key-{entry.id}">API key:</label>
	<div id="video-key-{entry.id}" title="Keys are kept in Settings → API keys.">
		<ApiKeyPicker selectedId={ed.keyId} onSelect={ed.chooseKey} />
	</div>

	<label for="video-model-{entry.id}">
		Model:
		<Tooltip
			label="About the model"
			text={serverKind ? SERVER_TIPS[serverKind].model : OPENROUTER_MODEL_TIP}
		/>
	</label>
	<select
		id="video-model-{entry.id}"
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

	{#if isOpenRouter}
		<label for="video-resolution-{entry.id}">Resolution:</label>
		<select
			id="video-resolution-{entry.id}"
			bind:value={resolution}
			onchange={saveOpenRouterOptions}
			disabled={tiers.length === 0}
			title="Higher resolutions cost more a second."
		>
			<option value="">{tiers.includes('720p') ? '720p' : (tiers[0] ?? 'Default')}</option>
			{#each tiers.filter((t) => t !== (tiers.includes('720p') ? '720p' : tiers[0])) as t (t)}
				<option value={t}>{t}</option>
			{/each}
		</select>

		<label for="video-limit-{entry.id}">Most per clip ($):</label>
		<input
			id="video-limit-{entry.id}"
			type="number"
			min="0"
			step="0.5"
			bind:value={maxClipUsd}
			onblur={saveOpenRouterOptions}
			title="A clip that would cost more is not made, and goes to the next model. OpenRouter can't cancel a clip once it is sent. 0 is no limit."
		/>
	{/if}
</div>

{#if isOpenRouter}
	<p class="help" title="Each clip is paid for from the key's OpenRouter credit.">
		Prompts and pictures are sent to OpenRouter.
	</p>
{/if}

<EntryProbeActions
	probing={ed.probing}
	disabled={!ed.url.trim() && !isOpenRouter}
	result={ed.probeResult}
	onProbe={ed.probe}
/>

{#if backend === 'llama-toolchest' && chosen?.video?.maxPixelFrames}
	<p
		class="help"
		title="Measure the instance at a larger size on llama-toolchest's Server page for longer clips."
	>
		{chosen.id} is measured for {chosen.video.maxPixelFrames.toLocaleString()} pixel-frames.
	</p>
{/if}

{#if backend === 'llama-toolchest' && ed.probeCount > 0 && instances.length > 0}
	<ToolchestModels kind="video" {instances} baseUrl={ed.url.trim()} />
{/if}

{#if backend === 'comfyui' && ed.probeCount > 0 && ed.probeResult && (ed.probeResult.ok || ed.probeResult.models)}
	<ComfyModels
		kind="video"
		baseUrl={ed.url.trim()}
		{apiKey}
		probeCount={ed.probeCount}
		onInstalled={() => void ed.probe()}
	/>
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
