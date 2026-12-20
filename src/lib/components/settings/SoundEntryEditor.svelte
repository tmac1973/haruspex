<script lang="ts">
	/**
	 * One sound model in Settings → Sound effects: its name, server, key and
	 * model (one of the server's sound instances), a Probe that asks the
	 * server, and a test sound.
	 */
	import { audioSrc } from '#lib/audio/url.ts';
	import AudioPlayer from '#lib/components/AudioPlayer.svelte';
	import Tooltip from '#lib/components/Tooltip.svelte';
	import { callRpc } from '#lib/ipc/transport.ts';
	import { errMessage } from '#lib/utils/error.ts';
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

	/** The chosen instance's credit, which its sounds show. */
	const credit = $derived(
		instances.find((i) => i.id === ed.model || i.modelSet === ed.model)?.attribution ?? null
	);

	// --- Test sound -------------------------------------------------------------

	let generating = $state(false);
	let stopped = false;
	let testError = $state('');
	let testHash = $state('');
	let elapsed = $state(0);

	/** One take on this model as saved. Rust makes it in the window and in a browser alike. */
	async function testSound() {
		if (generating) {
			stopped = true;
			void callRpc('sound_test_stop', { id: entry.id }).catch((e: unknown) => {
				testError = errMessage(e);
			});
			return;
		}
		generating = true;
		stopped = false;
		testError = '';
		testHash = '';
		elapsed = 0;
		const started = Date.now();
		const tick = setInterval(() => (elapsed = Math.round((Date.now() - started) / 1000)), 1000);
		try {
			testHash = await callRpc<string>('sound_test_generation', { id: entry.id });
		} catch (e) {
			// Stopped: nothing went wrong.
			if (!stopped) testError = errMessage(e);
		} finally {
			clearInterval(tick);
			generating = false;
		}
	}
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

{#if credit}
	<p class="help">
		Its sounds show
		<a href={credit.url} target="_blank" rel="noopener noreferrer">{credit.text}</a>, as its licence
		asks.
	</p>
{/if}

{#if ed.probeCount > 0 && instances.length > 0}
	<ToolchestModels kind="sound" {instances} baseUrl={ed.url.trim()} />
{/if}

<div class="actions">
	<button
		onclick={testSound}
		disabled={!generating && (!ed.url.trim() || !ed.model)}
		title="Makes one 3-second take. A stopped model starts first, which can take a minute."
	>
		{generating ? 'Stop' : 'Make a test sound'}
	</button>
	{#if generating}<span class="detail">Making it… {elapsed} s</span>{/if}
	{#if testError}<span class="detail bad">{testError}</span>{/if}
</div>
{#if testHash}
	<AudioPlayer src={audioSrc(testHash) ?? ''} title="Test sound" />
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

	.actions {
		display: flex;
		align-items: center;
		gap: 10px;
		flex-wrap: wrap;
		margin-top: 6px;
	}

	.detail {
		font-size: 0.85em;
		color: var(--text-muted, #888);
	}

	.detail.bad {
		color: var(--error, #c33);
	}
</style>
