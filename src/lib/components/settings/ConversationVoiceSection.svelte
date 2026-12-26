<script lang="ts" module>
	/** Counts the voices chosen. A copy may take minutes, and only the last choice counts. */
	let choices = 0;
	/** Voices are copied one after the other, also when the page was left meanwhile. */
	let copying: Promise<unknown> = Promise.resolve();
</script>

<script lang="ts">
	/**
	 * Settings → Audio → Conversation voice: the voice of spoken conversations, one
	 * of Pocket TTS's, a copy of a saved voice, or the text-to-speech voice.
	 * Copying needs a model that Kyutai gives only to people who accept their
	 * terms, so the user downloads it and adds it here.
	 */
	import { open } from '@tauri-apps/plugin-dialog';
	import { KOKORO, POCKET_VOICES, savedVoiceValue } from '#lib/audio/pocketVoices.ts';
	import type { PocketStatus } from '#lib/ipc/gen/PocketStatus.ts';
	import type { SavedVoice } from '#lib/ipc/gen/SavedVoice.ts';
	import { rpc } from '#lib/ipc/rpc.ts';
	import { isTauriRuntime } from '#lib/ipc/transport.ts';
	import {
		DEFAULT_CONVERSATION_VOICE,
		getLiveSettings,
		updateSettings
	} from '#lib/stores/settings.ts';
	import { errMessage } from '#lib/utils/error.ts';
	import { openInBrowser } from '#lib/utils/openInBrowser.ts';

	const MODEL_PAGE = 'https://huggingface.co/kyutai/pocket-tts';
	const READ_ALL =
		"Reads tables, lists and all of what you approve, for when you can't see the screen.";

	/** The saved voices, as the section below lists them. */
	let { voices }: { voices: SavedVoice[] } = $props();

	const setting = $derived(getLiveSettings().conversationVoice);
	const readAll = $derived(getLiveSettings().conversationReadAll);
	let status = $state<PocketStatus | null>(null);
	/** The saved voice that was picked and has no copy yet. */
	let picked = $state<string | null>(null);
	const wanted = $derived(voices.some((v) => v.id === picked) ? picked : null);
	let busy = $state<string | null>(null);
	let error = $state<string | null>(null);

	const unavailable = $derived(status?.unavailable ?? null);
	/** Why saved voices without a copy can't be picked; null when they can. */
	const noCopies = $derived(
		status === null || status.canCopy || isTauriRuntime()
			? null
			: 'Copying a voice needs a file that is added in the desktop app.'
	);

	/** What speaks: as in Rust, the default for a voice that is gone. */
	const speaking = $derived.by(() => {
		if (setting === KOKORO || unavailable) return KOKORO;
		const known =
			POCKET_VOICES.some((v) => v.value === setting) ||
			voices.some((v) => savedVoiceValue(v.id) === setting && status?.copied.includes(v.id));
		return known || status === null ? setting : DEFAULT_CONVERSATION_VOICE;
	});
	const shown = $derived(wanted === null ? speaking : savedVoiceValue(wanted));

	async function refresh() {
		try {
			status = await rpc.pocket_tts_status();
		} catch (e) {
			console.warn('Could not read what conversations can speak with:', e);
		}
	}

	$effect(() => {
		// A deleted voice takes its copy with it, and another page may have made one.
		void voices;
		void setting;
		void refresh();
	});

	function save(value: string) {
		picked = null;
		updateSettings({ conversationVoice: value });
	}

	async function choose(value: string) {
		const choice = ++choices;
		busy = null;
		error = null;
		const saved = voices.find((v) => savedVoiceValue(v.id) === value);
		if (!saved || status?.copied.includes(saved.id)) return save(value);
		picked = saved.id;
		if (status?.canCopy) await copy(saved.id, choice);
	}

	/** Do `work`, saying `what` meanwhile and why it failed, until another voice is chosen. */
	async function run(choice: number, what: string, work: () => Promise<unknown>): Promise<boolean> {
		busy = what;
		error = null;
		try {
			await work();
			return choice === choices;
		} catch (e) {
			if (choice === choices) error = errMessage(e);
			return false;
		} finally {
			if (choice === choices) busy = null;
		}
	}

	async function copy(id: string, choice: number) {
		const copied = await run(choice, 'Copying the voice…', () => {
			const work = copying.then(async () => {
				if (choice === choices) await rpc.pocket_tts_voice_copy({ id });
			});
			copying = work.catch(() => {});
			return work;
		});
		if (choice === choices && !copied) picked = null;
		await refresh();
		if (copied && choice === choices) save(savedVoiceValue(id));
	}

	async function addFile() {
		const path = await open({
			multiple: false,
			directory: false,
			filters: [{ name: 'Model', extensions: ['safetensors'] }]
		});
		if (typeof path !== 'string') return;
		const choice = choices;
		const added = await run(choice, 'Adding the file…', () =>
			rpc.pocket_tts_cloning_model_add({ path })
		);
		await refresh();
		if (added && wanted !== null) await copy(wanted, choice);
	}

	function toggleReadAll() {
		updateSettings({ conversationReadAll: !readAll });
	}
</script>

<section class="settings-section">
	<h2>
		<span id="conversation-voice">Conversation voice</span>
		<span class="used-for">Conversations from the mic menu</span>
	</h2>
	<select
		aria-labelledby="conversation-voice"
		value={shown}
		title={unavailable ?? noCopies}
		onchange={(e) => choose(e.currentTarget.value)}
	>
		{#each POCKET_VOICES as voice (voice.value)}
			<option value={voice.value} disabled={unavailable !== null} title={unavailable}>
				{voice.name}
			</option>
		{/each}
		{#each voices as voice (voice.id)}
			{@const why = unavailable ?? (status?.copied.includes(voice.id) ? null : noCopies)}
			<option value={savedVoiceValue(voice.id)} disabled={why !== null} title={why}>
				{voice.name} (saved voice)
			</option>
		{/each}
		<option value={KOKORO}>Text-to-speech voice (Kokoro)</option>
	</select>
	<div role="status">
		{#if busy}
			<p class="detail">{busy}</p>
		{:else if wanted !== null}
			<p
				class="detail"
				title="Accept the terms on that page and download languages/english/model.safetensors, about 220 MB."
			>
				Copying a voice needs a file from Kyutai.
			</p>
		{/if}
	</div>
	{#if wanted !== null && !busy}
		<div class="actions">
			<button class="btn btn-small" onclick={() => openInBrowser(MODEL_PAGE)}>
				Get the file…
			</button>
			<button class="btn btn-small" onclick={addFile}>Add file…</button>
		</div>
	{/if}
	{#if error}
		<p class="detail bad" role="alert">{error}</p>
	{/if}
	<label class="toggle-row" title={READ_ALL}>
		<input type="checkbox" checked={readAll} title={READ_ALL} onchange={toggleReadAll} />
		<strong>Read whole replies aloud</strong>
	</label>
</section>

<style>
	select {
		width: 100%;
		padding: 8px 12px;
		border: 1px solid var(--border);
		border-radius: 6px;
		font-size: 0.9rem;
		background-color: var(--bg-primary);
		color: var(--text-primary);
		color-scheme: light dark;
	}

	select option {
		background-color: var(--bg-primary);
		color: var(--text-primary);
	}

	.actions {
		display: flex;
		gap: 8px;
	}

	.detail {
		margin: 6px 0;
		font-size: 0.85em;
		color: var(--text-muted, #888);
		overflow-wrap: anywhere;
	}

	.detail.bad {
		color: var(--error, #c33);
	}

	/* Global .toggle-row supplies the base style; sections add row padding. */
	.toggle-row {
		padding: 8px 0;
	}
</style>
