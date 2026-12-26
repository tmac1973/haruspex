<script lang="ts">
	import { callRpc } from '#lib/ipc/transport.ts';
	import { onMount } from 'svelte';
	import { getSettings, updateSettings } from '#lib/stores/settings.ts';
	import {
		SPEECH_LANGUAGES,
		speechLanguage,
		speechModel as asSpeechModel
	} from '#lib/audio/speechChoice.ts';
	import { TTS_VOICES } from '#lib/audio/voices.ts';
	import InstanceOnly from '#lib/components/settings/InstanceOnly.svelte';
	import SpeechEngineSection from '#lib/components/settings/SpeechEngineSection.svelte';
	import SavedVoicesSection from '#lib/components/settings/SavedVoicesSection.svelte';
	import ConversationVoiceSection from '#lib/components/settings/ConversationVoiceSection.svelte';
	import { conversationOffered } from '#lib/audio/conversation/controller.svelte.ts';
	import type { SavedVoice } from '#lib/ipc/gen/SavedVoice.ts';

	const voiceOptions = TTS_VOICES;

	let ttsVoice = $state(getSettings().ttsVoice);
	let savedVoices = $state<SavedVoice[]>([]);
	let ttsReadTablesByColumn = $state(getSettings().ttsReadTablesByColumn);
	let outputDevices = $state<string[]>(['System Default']);
	let inputDevices = $state<string[]>(['System Default']);
	let audioOutputDevice = $state(getSettings().audioOutputDevice || 'System Default');
	let audioInputDevice = $state(getSettings().audioInputDevice || 'System Default');
	let speechModel = $state(getSettings().speechModel);
	let spokenLanguage = $state(getSettings().speechLanguage);

	function setTtsVoice(voice: string) {
		ttsVoice = voice;
		updateSettings({ ttsVoice: voice });
	}

	function toggleTableReading() {
		ttsReadTablesByColumn = !ttsReadTablesByColumn;
		updateSettings({ ttsReadTablesByColumn });
	}

	async function refreshOutputDevices() {
		try {
			outputDevices = await callRpc<string[]>('list_audio_output_devices');
		} catch {
			// ignore
		}
	}

	async function refreshInputDevices() {
		try {
			inputDevices = await callRpc<string[]>('list_audio_input_devices');
		} catch {
			// ignore
		}
	}

	function setOutputDevice(device: string) {
		audioOutputDevice = device;
		updateSettings({ audioOutputDevice: device === 'System Default' ? '' : device });
	}

	function setInputDevice(device: string) {
		audioInputDevice = device;
		updateSettings({ audioInputDevice: device === 'System Default' ? '' : device });
	}

	function setSpeechModel(model: string) {
		speechModel = asSpeechModel(model);
		updateSettings({ speechModel });
	}

	function setSpokenLanguage(language: string) {
		spokenLanguage = speechLanguage(language);
		updateSettings({ speechLanguage: spokenLanguage });
	}

	onMount(() => {
		void refreshOutputDevices();
		void refreshInputDevices();
	});
</script>

<section class="settings-section">
	<h2>
		Voice
		<span
			class="used-for"
			title="Click the speaker icon on an answer, or press F3. Also speaks audio files when the speech engine is Kokoro."
		>
			Reading answers aloud
		</span>
	</h2>
	<div class="voice-select">
		<label for="tts-voice">Text-to-speech voice:</label>
		<select
			id="tts-voice"
			value={ttsVoice}
			onchange={(e) => setTtsVoice((e.target as HTMLSelectElement).value)}
		>
			{#each voiceOptions as voice (voice.id)}
				<option value={voice.id}>{voice.name}</option>
			{/each}
		</select>
	</div>
	<InstanceOnly>
		<label class="toggle-row">
			<input type="checkbox" checked={ttsReadTablesByColumn} onchange={toggleTableReading} />
			<div>
				<strong>Read tables by subject</strong>
				<span>Read all data for each column subject, instead of row by row</span>
			</div>
		</label>
	</InstanceOnly>
</section>

{#if conversationOffered()}
	<ConversationVoiceSection voices={savedVoices} />
{/if}

<InstanceOnly>
	<SpeechEngineSection />
</InstanceOnly>

<SavedVoicesSection bind:voices={savedVoices} />

<section class="settings-section">
	<h2>Audio Devices</h2>
	<div class="device-select">
		<label for="output-device">Audio output (TTS playback):</label>
		<div class="device-row">
			<select
				id="output-device"
				value={audioOutputDevice}
				onchange={(e) => setOutputDevice((e.target as HTMLSelectElement).value)}
			>
				{#each outputDevices as device (device)}
					<option value={device}>{device}</option>
				{/each}
			</select>
			<button class="btn btn-small" onclick={refreshOutputDevices}>Refresh</button>
		</div>
	</div>
	<div class="device-select">
		<label for="input-device">Audio input (microphone):</label>
		<div class="device-row">
			<select
				id="input-device"
				value={audioInputDevice}
				onchange={(e) => setInputDevice((e.target as HTMLSelectElement).value)}
			>
				{#each inputDevices as device (device)}
					<option value={device}>{device}</option>
				{/each}
			</select>
			<button class="btn btn-small" onclick={refreshInputDevices}>Refresh</button>
		</div>
	</div>
	<InstanceOnly>
		<div class="device-select">
			<label
				for="voice-input-model"
				title="Cohere Nano: about 470 MB, on the processor. Whisper large-v3-turbo: about 1.6 GB, on the graphics card, shared with the video tools. Used from the next voice input."
			>
				Speech model:
			</label>
			<div class="device-row">
				<select
					id="voice-input-model"
					value={speechModel}
					onchange={(e) => setSpeechModel((e.target as HTMLSelectElement).value)}
				>
					<option value="nano">Cohere Nano (14 languages)</option>
					<option value="large-v3-turbo">Whisper large-v3-turbo (about 99 languages)</option>
				</select>
			</div>
		</div>
	</InstanceOnly>
	{#if speechModel === 'nano'}
		<div class="device-select">
			<label for="speech-language" title="Naming the language helps with short phrases.">
				Spoken language:
			</label>
			<div class="device-row">
				<select
					id="speech-language"
					title="Naming the language helps with short phrases."
					value={spokenLanguage}
					onchange={(e) => setSpokenLanguage((e.target as HTMLSelectElement).value)}
				>
					{#each SPEECH_LANGUAGES as language (language.id)}
						<option value={language.id}>{language.name}</option>
					{/each}
				</select>
			</div>
		</div>
	{/if}
	<p class="hint">Select audio devices or use "System Default" to follow OS settings.</p>
</section>

<style>
	.hint {
		margin: 8px 0 0 0;
	}

	.voice-select {
		margin-bottom: 8px;
	}

	.voice-select label,
	.device-select label {
		display: block;
		font-size: 0.85rem;
		font-weight: 500;
		margin-bottom: 6px;
	}

	.voice-select select {
		width: 100%;
		padding: 8px 12px;
		border: 1px solid var(--border);
		border-radius: 6px;
		font-size: 0.9rem;
		background-color: var(--bg-primary);
		color: var(--text-primary);
		color-scheme: light dark;
	}

	.voice-select select option,
	.device-row select option {
		background-color: var(--bg-primary);
		color: var(--text-primary);
	}

	.device-select {
		margin-bottom: 12px;
	}

	.device-row {
		display: flex;
		gap: 8px;
		align-items: center;
	}

	.device-row select {
		flex: 1;
		padding: 8px 12px;
		border: 1px solid var(--border);
		border-radius: 6px;
		font-size: 0.9rem;
		background-color: var(--bg-primary);
		color: var(--text-primary);
		color-scheme: light dark;
	}

	/* Global .toggle-row supplies the base style; sections add row padding. */
	.toggle-row {
		padding: 8px 0;
	}
</style>
