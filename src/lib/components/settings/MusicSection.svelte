<script lang="ts">
	/**
	 * Settings → Music generation: the music models `generate_music` and
	 * `edit_music` use, in the order they try them (`#lib/music/route.ts`),
	 * the default length, a test clip, and the audio cache.
	 */
	import { randomSeed } from '#lib/utils/random.ts';
	import { callRpc, isTauriRuntime } from '#lib/ipc/transport.ts';
	import { audioSrc } from '#lib/audio/url.ts';
	import { loggedFallback } from '#lib/debugLog.ts';
	import { errMessage } from '#lib/utils/error.ts';
	import { getSettings, updateSettings } from '#lib/stores/settings.ts';
	import AudioPlayer from '#lib/components/AudioPlayer.svelte';
	import GenerationModelList from '#lib/components/settings/GenerationModelList.svelte';
	import MusicEntryEditor from '#lib/components/settings/MusicEntryEditor.svelte';
	import { musicBackendForEntry } from '#lib/music/index.ts';
	import {
		MUSIC_BACKEND_LABEL,
		addMusicModel,
		allMusicEntries,
		moveMusicModel,
		removeMusicModel,
		saveMusicCaps,
		setMusicModelEnabled
	} from '#lib/music/entries.ts';
	import { musicCapabilityLine } from '#lib/music/capabilityLine.ts';
	import { routeMusic } from '#lib/music/route.ts';
	import { describeMusicProgress } from '#lib/music/progress.ts';
	import type { MusicModelEntry, MusicProgress } from '#lib/music/types.ts';
	import type { ProbeLike } from '#lib/generation/checkAll.ts';
	import { invalidateTypeAvailability } from '#lib/agent/jobs/types/availability.svelte.ts';
	import { hostOf } from '#lib/toolchest/client.ts';
	import { inferenceToolchest, toolchestHint } from '#lib/toolchest/detect.ts';

	/** The shortest and longest song a request may ask for, in seconds. */
	const MIN_SEC = 5;
	const MAX_SEC = 600;

	let entries = $state<MusicModelEntry[]>(allMusicEntries());
	const refresh = () => (entries = allMusicEntries());
	let openId = $state<string | null>(null);
	let defaultSec = $state(getSettings().musicDefaultDurationSec);

	/** "llama-toolchest on host has music models", while there are none here. */
	let hint = $state<{ host: string; count: number } | null>(null);
	void toolchestHint('music').then((h) => (hint = h));

	let cacheBytes = $state<number | null>(null);
	async function refreshCache() {
		cacheBytes = await callRpc<number>('audio_cache_size').catch(
			loggedFallback(null, 'settings', 'could not read the audio cache size')
		);
	}
	void refreshCache();

	function place(e: MusicModelEntry): string {
		const host = e.url.trim() ? hostOf(e.url) : 'no address';
		return `${MUSIC_BACKEND_LABEL[e.backend]} on ${host}`;
	}

	function add() {
		// The inference server, when it is a toolchest, usually has the music models too.
		const found = inferenceToolchest();
		openId = found
			? addMusicModel('llama-toolchest', { url: found.baseUrl, keyId: found.apiKeyId })
			: addMusicModel('llama-toolchest');
		refresh();
		invalidateTypeAvailability();
	}

	/** One row for Check all: probe it, and keep what it can do when it answers. */
	async function check(e: MusicModelEntry): Promise<ProbeLike> {
		const b = musicBackendForEntry(e);
		if (!b) return { ok: false, detail: `${MUSIC_BACKEND_LABEL[e.backend]} isn't in this build.` };
		const result = await b.probe();
		if (result.ok) {
			saveMusicCaps(e.id, await b.capabilities());
			refresh();
		}
		return result;
	}

	function remove(e: MusicModelEntry) {
		removeMusicModel(e.id);
		refresh();
		if (openId === e.id) openId = null;
		invalidateTypeAvailability();
	}

	function saveDefault() {
		const n = Math.round(Number(defaultSec));
		defaultSec = Number.isFinite(n) ? Math.min(MAX_SEC, Math.max(MIN_SEC, n)) : 30;
		updateSettings({ musicDefaultDurationSec: defaultSec });
	}

	let generating = $state(false);
	let testError = $state('');
	let testSrc = $state('');
	let testProgress = $state('');
	let controller: AbortController | null = null;

	async function testGeneration() {
		if (generating) {
			controller?.abort();
			// In a browser the test runs on the computer Haruspex runs on.
			if (!isTauriRuntime()) {
				void callRpc('music_test_stop').catch((e: unknown) => {
					testError = errMessage(e);
				});
			}
			return;
		}
		generating = true;
		testError = '';
		testSrc = '';
		controller = new AbortController();
		const started = Date.now();
		let latest: MusicProgress | null = { phase: 'queued' };
		const show = () =>
			(testProgress = describeMusicProgress(latest, Math.round((Date.now() - started) / 1000)));
		show();
		const tick = setInterval(show, 1000);
		try {
			// In a browser the computer Haruspex runs on makes it, with the
			// server and key as saved there, and keeps it.
			if (!isTauriRuntime()) {
				const hash = await callRpc<string>('music_test_generation');
				testSrc = audioSrc(hash) ?? '';
				return;
			}
			// Not linked to a chat: the cache keeps it for an hour, then lets it go.
			const routed = await routeMusic(
				{ task: 'text2music', uploads: false },
				{ signal: controller.signal }
			);
			const result = await routed.backend.generate(
				{
					title: 'Test clip',
					caption: 'short upbeat chiptune loop',
					instrumental: true,
					durationSec: 10,
					seed: randomSeed(),
					format: 'mp3'
				},
				{
					signal: controller.signal,
					onProgress: (p) => {
						latest = p;
						show();
					}
				}
			);
			testSrc = result.url;
		} catch (e) {
			// Stopped: nothing went wrong.
			if (!controller?.signal.aborted) testError = errMessage(e);
		} finally {
			clearInterval(tick);
			generating = false;
			testProgress = '';
			controller = null;
			void refreshCache();
		}
	}

	async function clearCache() {
		try {
			await callRpc('audio_cache_clear');
		} catch (e) {
			testError = errMessage(e);
		}
		await refreshCache();
	}

	const cacheLabel = $derived(
		cacheBytes === null
			? ''
			: cacheBytes < 1024 * 1024
				? `${Math.round(cacheBytes / 1024)} KB`
				: `${Math.round(cacheBytes / (1024 * 1024))} MB`
	);
</script>

<section class="settings-section">
	<h2>Music models</h2>
	<p
		class="help"
		title="A model that doesn't answer, or can't do what was asked, is passed over for the next. The chat model can also name one."
	>
		Music generation uses the first model in this list that can make the song.
	</p>
	{#if entries.length === 0}
		<p class="help">None yet; music generation is off until you add one.</p>
		{#if hint}
			<p class="help">llama-toolchest on {hint.host} has music models.</p>
		{/if}
	{/if}

	<GenerationModelList
		{entries}
		{place}
		capsLine={(e) => (e.caps ? musicCapabilityLine(e.caps) : null)}
		onMove={(id, delta) => (moveMusicModel(id, delta), refresh())}
		onEnable={(e, on) => (setMusicModelEnabled(e.id, on), refresh(), invalidateTypeAvailability())}
		onRemove={remove}
		{check}
		bind:openId
	>
		{#snippet editor(e: MusicModelEntry)}
			<MusicEntryEditor entry={e} onChange={refresh} />
		{/snippet}
	</GenerationModelList>

	<div class="actions">
		<button onclick={add}>Add model</button>
	</div>
</section>

{#if entries.some((e) => !e.disabled)}
	<section class="settings-section">
		<h2>Songs</h2>
		<div class="fields">
			<label for="music-length">Default length:</label>
			<input
				id="music-length"
				type="number"
				min={MIN_SEC}
				max={MAX_SEC}
				bind:value={defaultSec}
				onblur={saveDefault}
				title="Seconds, when a request names no length. 5 to 240."
			/>
		</div>
		<div class="actions">
			<button onclick={testGeneration}>{generating ? 'Stop' : 'Make a test clip'}</button>
			{#if testProgress}<span class="detail">{testProgress}</span>{/if}
			{#if testError}<span class="detail bad">{testError}</span>{/if}
		</div>
		{#if testSrc}
			<AudioPlayer src={testSrc} title="Test clip" />
		{/if}
	</section>
{/if}

<section class="settings-section">
	<h2>Audio cache</h2>
	<div class="actions">
		<span class="detail">{cacheLabel ? `Songs kept: ${cacheLabel}` : ''}</span>
		<button
			onclick={clearCache}
			title="Songs a chat or Code session plays stay until it is deleted."
		>
			Clear unused audio
		</button>
	</div>
</section>

<style>
	/* Label, then its control, one per line, as in Settings → Image generation. */
	.fields {
		display: grid;
		grid-template-columns: max-content minmax(0, 1fr);
		align-items: center;
		gap: 8px 12px;
		margin-top: 8px;
	}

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
