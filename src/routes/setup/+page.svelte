<script lang="ts">
	import { isTauriRuntime } from '#lib/ipc/transport.ts';
	import ReportIssueButton from '#lib/components/ReportIssueButton.svelte';
	import { appLog, serverLog } from '#lib/reportLogs.ts';
	import { onMount } from 'svelte';
	import { invoke } from '@tauri-apps/api/core';
	import { open } from '@tauri-apps/plugin-dialog';
	import { goto } from '$app/navigation';
	import {
		getStep,
		getHardware,
		getSelectedModel,
		getDownloadProgress,
		getDownloadError,
		getTestResult,
		getTestResponse,
		getTestStatusMessage,
		getModels,
		setStep,
		setSelectedModel,
		chooseOffloadAlternative,
		isOffloadChosen,
		detectHardware,
		startDownload,
		useDownloadedModel,
		cancelDownload,
		importModel,
		runTestQuery,
		enterModeStep,
		confirmMode,
		getLeanChoice,
		setLeanChoice,
		getLeanReason,
		isModeRemote
	} from '#lib/stores/setup.svelte.ts';
	import ModeSelector from '#lib/components/ModeSelector.svelte';
	import {
		getSettings,
		updateInferenceBackend,
		type InferenceBackendConfig
	} from '#lib/stores/settings.ts';
	import { enterRemoteMode } from '#lib/stores/llamaServer.svelte.ts';
	import { fetchModelForDefault } from '#lib/stores/memory.svelte.ts';
	import { formatBytes, formatBytesPerSecond } from '#lib/utils/format.ts';
	import InferenceBackendForm from '#lib/components/InferenceBackendForm.svelte';

	const step = $derived(getStep());
	const hardware = $derived(getHardware());
	const selectedModel = $derived(getSelectedModel());
	const progress = $derived(getDownloadProgress());
	const downloadError = $derived(getDownloadError());
	const testResult = $derived(getTestResult());
	const testResponse = $derived(getTestResponse());
	const testStatusMessage = $derived(getTestStatusMessage());
	const models = $derived(getModels());
	const offloadChosen = $derived(isOffloadChosen());
	const offloadModel = $derived(
		hardware?.offload_alternative
			? models.find((m) => m.id === hardware.offload_alternative?.model_id)
			: undefined
	);

	const selectedDownloaded = $derived(
		models.find((m) => m.id === selectedModel)?.downloaded ?? false
	);

	// The wizard is normally reached because there's no model yet, but it can
	// also be opened deliberately from Settings. In that case the user has a
	// working install to go back to, so give them a way out.
	let canExit = $state(false);
	onMount(async () => {
		try {
			canExit = await invoke<boolean>('has_any_model');
		} catch {
			canExit = false;
		}
	});

	function estimatedTime(progress: {
		downloaded: number;
		total: number;
		speed_bps: number;
	}): string {
		if (progress.speed_bps <= 0) return '';
		const remaining = progress.total - progress.downloaded;
		const seconds = Math.ceil(remaining / progress.speed_bps);
		if (seconds < 60) return `${seconds}s remaining`;
		if (seconds < 3600) return `${Math.ceil(seconds / 60)}m remaining`;
		return `${Math.floor(seconds / 3600)}h ${Math.ceil((seconds % 3600) / 60)}m remaining`;
	}

	async function goToHardware() {
		setStep('hardware');
		await detectHardware();
	}

	async function goToDownload() {
		setStep('download');
		void startDownload();
	}

	async function handleImport() {
		const selected = await open({
			multiple: false,
			filters: [{ name: 'GGUF Models', extensions: ['gguf'] }]
		});
		if (selected) {
			const success = await importModel(selected as string);
			if (success) {
				setStep('test');
				void runTestQuery();
			}
		}
	}

	function goToTest() {
		setStep('test');
		void runTestQuery();
	}

	// Escape hatch from the download step: abort the in-flight download the
	// same way Cancel does, then return to the model picker. The hardware
	// detection results live in the setup store, so no re-probe happens; the
	// partial download stays on disk and resumes if they re-pick this model.
	async function chooseDifferentModel() {
		await cancelDownload();
		setStep('hardware');
	}

	function goToChat() {
		void goto('/');
	}

	// Remote-inference setup state. A local mirror of the settings
	// inferenceBackend config that the shared <InferenceBackendForm />
	// mutates in place. We commit to settings and finish the wizard
	// via finishRemoteSetup() once the user's tested their connection.
	let remoteConfig = $state<InferenceBackendConfig>({
		...getSettings().inferenceBackend,
		mode: 'remote'
	});

	function onRemoteConfigChange(next: InferenceBackendConfig) {
		remoteConfig = next;
	}

	function goToRemote() {
		setStep('remote');
	}

	function backToWelcome() {
		setStep('welcome');
	}

	const remoteReady = $derived(
		remoteConfig.remoteBaseUrl.length > 0 &&
			remoteConfig.remoteModelId.length > 0 &&
			remoteConfig.remoteBackendKind !== null
	);

	const leanReason = $derived(getLeanReason());

	function finishRemoteSetup() {
		// Persist the config + flip mode to remote. The layout's next
		// startup pass will see `mode === 'remote'` and skip the local
		// sidecar entirely. We also update the server store here so the
		// status badge switches over without needing a reload.
		updateInferenceBackend({ ...remoteConfig, mode: 'remote' });
		enterRemoteMode(remoteConfig.remoteBaseUrl, remoteConfig.remoteModelId);
		void fetchModelForDefault();
		void goto('/');
	}
</script>

<div class="wizard">
	{#if step === 'welcome'}
		<div class="wizard-step">
			<h1>Welcome to Haruspex</h1>
			<p class="subtitle">Private AI that runs entirely on your computer.</p>
			<div class="features">
				<div class="feature">
					<span class="feature-icon">&#128274;</span>
					<div>
						<strong>Your conversations and AI responses stay on your device.</strong>
						<p>
							Web research sends search queries to the web, and the optional cloud backend
							(OpenRouter) is off by default and clearly labeled.
						</p>
					</div>
				</div>
				<div class="feature">
					<span class="feature-icon">&#127760;</span>
					<div>
						<strong>Web research</strong>
						<p>Search the web for current information when needed.</p>
					</div>
				</div>
				<div class="feature">
					<span class="feature-icon">&#9889;</span>
					<div>
						<strong>No accounts needed</strong>
						<p>No sign-up, no API keys, no subscriptions.</p>
					</div>
				</div>
			</div>
			{#if canExit}
				<button class="exit-setup" onclick={() => goto('/')}>&#8592; Back to Haruspex</button>
			{/if}
			<p class="wizard-choice-intro">How do you want to run the model?</p>
			<div class="wizard-choice">
				<button class="choice-btn primary" onclick={goToHardware}>
					<span class="choice-icon">&#128229;</span>
					<div class="choice-text">
						<strong>Download a model</strong>
						<span>
							Recommended. Haruspex detects your GPU, picks a model that fits, and manages
							everything for you.
						</span>
					</div>
				</button>
				<button class="choice-btn" onclick={goToRemote}>
					<span class="choice-icon">&#128268;</span>
					<div class="choice-text">
						<strong>Connect to an existing server</strong>
						<span>
							Advanced. Point Haruspex at an inference server you already run (LM Studio, Ollama,
							llama.cpp, llama-toolchest, etc.). No model download required.
						</span>
					</div>
				</button>
			</div>
		</div>
	{:else if step === 'remote'}
		<div class="wizard-step wide">
			<h1>Connect to an inference server</h1>
			<p class="subtitle">
				Haruspex will route chat requests to your server instead of running its own
				<code>llama-server</code>.
			</p>
			<InferenceBackendForm config={remoteConfig} onConfigChange={onRemoteConfigChange} />
			<div class="wizard-actions">
				<button class="secondary-btn" onclick={backToWelcome}>Back</button>
				<button
					class="primary-btn"
					disabled={!remoteReady}
					onclick={() => enterModeStep(true, remoteConfig.remoteModelId || null)}
				>
					Continue
				</button>
			</div>
			<p class="hint">
				You can change the backend later from Settings. To download a local model instead, go back
				and pick "Download a model".
			</p>
		</div>
	{:else if step === 'hardware'}
		<div class="wizard-step">
			<h1>Checking your hardware</h1>
			{#if hardware}
				<div class="hardware-info">
					<div class="hw-row">
						<span class="hw-label">GPU</span>
						<span class="hw-value">
							{#if hardware.gpu_available}
								{hardware.gpu_name || hardware.gpu_api || 'Available'}
								<span class="badge good">{hardware.gpu_api}</span>
								{#if hardware.gpu_integrated}
									<span class="badge warn">Integrated</span>
								{/if}
							{:else}
								<span class="badge neutral">CPU only (slower but works)</span>
							{/if}
						</span>
					</div>
					{#if hardware.gpu_vram_mb}
						<div
							class="hw-row"
							title={hardware.gpu_integrated
								? 'System memory the integrated GPU may use. It is RAM, not memory of its own, and says nothing about speed.'
								: hardware.gpu_api === 'Metal'
									? 'The share of unified memory macOS lets the GPU use. The recommendation also allows for what other apps are using now.'
									: undefined}
						>
							<span class="hw-label">
								{hardware.gpu_integrated || hardware.gpu_api === 'Metal' ? 'Shared memory' : 'VRAM'}
							</span>
							<span class="hw-value">
								{formatBytes(hardware.gpu_vram_mb * 1048576)}
							</span>
						</div>
					{/if}
					<div class="hw-row">
						<span class="hw-label">RAM</span>
						<span class="hw-value">
							{formatBytes(hardware.available_ram_mb * 1048576)} available of {formatBytes(
								hardware.total_ram_mb * 1048576
							)}
						</span>
					</div>
					{#if hardware.gpu_integrated_slow}
						<p
							class="hw-warn"
							title="Integrated graphics read the model from system memory, which is much slower than a graphics card's. A graphics card with 8 GB or more runs the larger models well."
						>
							Integrated graphics: a small model is recommended, as larger ones run slowly here.
						</p>
					{/if}
				</div>

				<div class="model-select">
					<label for="model">Model to download:</label>
					<select
						id="model"
						value={selectedModel}
						onchange={(e) => setSelectedModel((e.target as HTMLSelectElement).value)}
					>
						{#each models as model (model.id)}
							<option value={model.id}>
								{model.id === hardware.recommended_quant ? '(recommended) ' : ''}
								{model.description}{model.downloaded ? ' (downloaded)' : ''}
							</option>
						{/each}
					</select>
					{#if hardware.recommended_projector_in_ram && selectedModel === hardware.recommended_quant}
						<p
							class="offload-alt"
							title="Turns on Settings → Inference → Keep the vision projector in system RAM, and sets KV cache quantization to q4_0. Images are read more slowly."
						>
							Uses a compact cache for a longer context.
						</p>
					{/if}
					{#if hardware.recommended_spill && selectedModel === hardware.recommended_quant}
						<p
							class="offload-alt"
							title="Turns on Settings → Inference → Let models use system RAM."
						>
							Runs partly in system RAM.
						</p>
					{:else if offloadModel && hardware.offload_alternative?.spill}
						<p
							class="offload-alt"
							title={`${offloadModel.description}. Turns on Settings → Inference → Let models use system RAM.`}
						>
							{#if offloadChosen}
								Using system RAM for the larger model: smarter, slower.
							{:else}
								Larger model using system RAM: smarter, slower.
								<button class="link-btn" onclick={chooseOffloadAlternative}>
									Use this instead
								</button>
							{/if}
						</p>
					{:else if offloadModel}
						<p
							class="offload-alt"
							title={`${offloadModel.description}. It reads only a small part of itself for each word, so it runs about as fast as the small model, but needs far more memory.`}
						>
							{#if offloadChosen}
								Using the larger model: smarter, about as fast here.
							{:else}
								Larger model: smarter, about as fast here, and a bigger download.
								<button class="link-btn" onclick={chooseOffloadAlternative}>
									Use this instead
								</button>
							{/if}
						</p>
					{/if}
				</div>

				<div class="actions">
					{#if selectedDownloaded}
						<button class="primary-btn" onclick={useDownloadedModel}>Use This Model</button>
					{:else}
						<button class="primary-btn" onclick={goToDownload}>Download Model</button>
					{/if}
					{#if isTauriRuntime()}
						<button class="secondary-btn" onclick={handleImport}>Use existing GGUF file</button>
					{/if}
					{#if canExit}
						<button class="secondary-btn" onclick={() => goto('/')}>Cancel</button>
					{/if}
				</div>
			{:else}
				<p class="loading">Detecting hardware...</p>
			{/if}
		</div>
	{:else if step === 'download'}
		<div class="wizard-step">
			<h1>Downloading model</h1>
			{#if progress}
				<div class="progress-info">
					<div class="progress-stage">{progress.stage}</div>
					<div class="progress-bar-container">
						<div
							class="progress-bar-fill"
							style="width: {progress.total > 0
								? (progress.downloaded / progress.total) * 100
								: 0}%"
						></div>
					</div>
					<div class="progress-details">
						<span>{formatBytes(progress.downloaded)} / {formatBytes(progress.total)}</span>
						<span>{formatBytesPerSecond(progress.speed_bps)}</span>
						<span>{estimatedTime(progress)}</span>
					</div>
					<div class="progress-percent">
						{progress.total > 0 ? Math.round((progress.downloaded / progress.total) * 100) : 0}%
					</div>
				</div>
				<button class="secondary-btn" onclick={cancelDownload}>Cancel</button>
			{/if}

			{#if downloadError}
				<div class="error-box">
					<p>{downloadError}</p>
					<button class="primary-btn" onclick={goToDownload}>Retry</button>
					<ReportIssueButton
						where="Setup: downloading the model"
						error={downloadError}
						log={appLog}
						logTitle="App log"
					/>
				</div>
			{/if}

			<!-- Escape hatch shown during the download AND on error — e.g. to
			     switch to the smaller model on a slow connection. -->
			<div>
				<button class="link-btn" onclick={chooseDifferentModel}>Choose a different model</button>
			</div>
		</div>
	{:else if step === 'test'}
		<div class="wizard-step">
			<h1>Testing the model</h1>
			{#if testResult === 'pending' || testResult === 'running'}
				<p class="loading">{testStatusMessage || 'Preparing test...'}</p>
				<div class="test-dots">
					<span class="dot"></span>
					<span class="dot"></span>
					<span class="dot"></span>
				</div>
			{:else if testResult === 'success'}
				<div class="test-success">
					<p class="test-label">Test response:</p>
					<blockquote>{testResponse}</blockquote>
					<p class="check">Everything is working!</p>
				</div>
				<button class="primary-btn" onclick={() => enterModeStep(false)}>Continue</button>
			{:else if testResult === 'error'}
				<div class="error-box">
					<p>
						{testStatusMessage || 'Something went wrong with the test.'} The model may still work fine.
					</p>
					<div class="actions">
						<button class="primary-btn" onclick={goToTest}>Retry</button>
						<button class="secondary-btn" onclick={() => enterModeStep(false)}>Skip</button>
						<ReportIssueButton
							where="Setup: testing the model"
							error={testStatusMessage || 'Something went wrong with the test.'}
							log={serverLog}
							logTitle="llama-server log"
						/>
					</div>
				</div>
			{/if}
		</div>
	{:else if step === 'mode'}
		<div class="wizard-step">
			<h1 title="You can change this later in Settings → General → Lean mode.">
				How much should Haruspex do?
			</h1>
			<ModeSelector
				name="lean-mode"
				value={getLeanChoice() ? 'lean' : 'full'}
				onchange={(v) => setLeanChoice(v === 'lean')}
				options={[
					{
						value: 'lean',
						title: leanReason ? 'Lean (recommended)' : 'Lean',
						description: 'Chat and research. Best for small models and slow machines.'
					},
					{
						value: 'full',
						title: leanReason ? 'Full' : 'Full (recommended)',
						description: 'Everything, including the Code and Shell tabs.'
					}
				]}
			/>
			{#if leanReason}
				<p class="hint mode-reason">
					{leanReason === 'small-model'
						? 'Lean is recommended for a model of 9B or smaller.'
						: 'Lean is recommended for a machine without a fast GPU.'}
				</p>
			{/if}
			<div class="wizard-actions">
				<button class="secondary-btn" onclick={() => setStep(isModeRemote() ? 'remote' : 'test')}>
					Back
				</button>
				<button
					class="primary-btn"
					onclick={() => {
						confirmMode();
						if (isModeRemote()) finishRemoteSetup();
						else setStep('done');
					}}
				>
					Continue
				</button>
			</div>
		</div>
	{:else if step === 'done'}
		<div class="wizard-step">
			<h1>You're ready to use Haruspex!</h1>
			<div class="features">
				<div class="feature">
					<span class="feature-icon">&#128172;</span>
					<p>Ask questions and get helpful answers</p>
				</div>
				<div class="feature">
					<span class="feature-icon">&#128269;</span>
					<p>Haruspex can search the web for current info</p>
				</div>
				<div class="feature">
					<span class="feature-icon">&#128736;</span>
					<p>Inference happens locally on your machine</p>
				</div>
			</div>
			<button class="primary-btn" onclick={goToChat}>Start chatting</button>
		</div>
	{/if}
</div>

<style>
	/* <main> clips its children, so the wizard takes the height below the
	   header (as the chat page does) and scrolls itself when a step is
	   taller. `margin: auto` on the step centres it while it fits and pins
	   it to the top once it doesn't — `align-items: center` would push the
	   overflow off the top, out of scroll reach. */
	.wizard {
		display: flex;
		box-sizing: border-box;
		height: calc(100vh - 45px);
		overflow-y: auto;
		padding: 32px;
	}

	.wizard-step {
		max-width: 520px;
		width: 100%;
		margin: auto;
		text-align: center;
	}

	.wizard-step.wide {
		max-width: 640px;
		text-align: left;
	}

	.wizard-step.wide h1,
	.wizard-step.wide .subtitle {
		text-align: left;
	}

	.wizard-step.wide .hint {
		margin-top: 16px;
	}

	.exit-setup {
		align-self: flex-start;
		background: none;
		border: none;
		color: var(--text-secondary);
		cursor: pointer;
		font-size: 0.85rem;
		padding: 4px 0;
	}

	.exit-setup:hover {
		color: var(--text-primary);
	}

	.wizard-choice-intro {
		color: var(--text-secondary);
		font-size: 0.95rem;
		margin: 8px 0 12px;
	}

	.wizard-choice {
		display: flex;
		flex-direction: column;
		gap: 10px;
		text-align: left;
		margin-bottom: 8px;
	}

	.choice-btn {
		display: flex;
		align-items: flex-start;
		gap: 12px;
		padding: 14px 18px;
		border: 1px solid var(--border);
		border-radius: 10px;
		background: var(--bg-primary);
		color: var(--text-primary);
		cursor: pointer;
		text-align: left;
		transition: border-color 0.15s;
	}

	.choice-btn:hover {
		border-color: var(--accent);
	}

	.choice-btn.primary {
		border-color: var(--accent);
		background: color-mix(in srgb, var(--accent) 8%, transparent);
	}

	.choice-icon {
		font-size: 1.6rem;
		flex-shrink: 0;
		line-height: 1.2;
	}

	.choice-text strong {
		display: block;
		font-size: 0.95rem;
		margin-bottom: 4px;
	}

	.choice-text span {
		display: block;
		font-size: 0.82rem;
		color: var(--text-secondary);
		line-height: 1.4;
	}

	.wizard-actions {
		display: flex;
		gap: 12px;
		justify-content: space-between;
		margin-top: 16px;
	}

	.wizard-actions .primary-btn:disabled {
		opacity: 0.5;
		cursor: not-allowed;
	}

	h1 {
		font-size: 1.5rem;
		margin: 0 0 8px 0;
		color: var(--text-primary);
	}

	.mode-reason {
		margin-top: 10px;
	}

	.subtitle {
		color: var(--text-secondary);
		margin: 0 0 32px 0;
		font-size: 1.05rem;
	}

	.features {
		text-align: left;
		margin: 24px 0 32px;
		display: flex;
		flex-direction: column;
		gap: 16px;
	}

	.feature {
		display: flex;
		align-items: flex-start;
		gap: 12px;
	}

	.feature-icon {
		font-size: 1.3rem;
		flex-shrink: 0;
		margin-top: 2px;
	}

	.feature strong {
		display: block;
		margin-bottom: 2px;
	}

	.feature p {
		margin: 0;
		color: var(--text-secondary);
		font-size: 0.9rem;
	}

	.primary-btn {
		padding: 10px 28px;
		background: var(--accent);
		color: var(--accent-contrast);
		border: none;
		border-radius: 8px;
		font-size: 1rem;
		font-weight: 600;
		cursor: pointer;
	}

	.primary-btn:hover {
		opacity: 0.9;
	}

	.secondary-btn {
		padding: 10px 28px;
		background: none;
		color: var(--text-secondary);
		border: 1px solid var(--border);
		border-radius: 8px;
		font-size: 0.9rem;
		cursor: pointer;
	}

	.secondary-btn:hover {
		background: var(--bg-secondary);
	}

	.link-btn {
		background: none;
		border: none;
		padding: 4px;
		margin-top: 16px;
		color: var(--accent);
		font-size: 0.85rem;
		text-decoration: underline;
		cursor: pointer;
	}

	.link-btn:hover {
		opacity: 0.85;
	}

	.actions {
		display: flex;
		gap: 12px;
		justify-content: center;
		margin-top: 24px;
	}

	/* Hardware */
	.hardware-info {
		background: var(--bg-secondary);
		border-radius: 8px;
		padding: 16px;
		margin: 24px 0;
		text-align: left;
	}

	.hw-row {
		display: flex;
		justify-content: space-between;
		align-items: center;
		padding: 6px 0;
	}

	.hw-row + .hw-row {
		border-top: 1px solid var(--border);
	}

	.hw-label {
		font-weight: 600;
		font-size: 0.9rem;
	}

	.hw-value {
		font-size: 0.9rem;
		color: var(--text-secondary);
	}

	.badge {
		display: inline-block;
		padding: 2px 8px;
		border-radius: 4px;
		font-size: 0.75rem;
		font-weight: 500;
		margin-left: 6px;
	}

	.badge.good {
		background: #dcfce7;
		color: #166534;
	}

	.badge.neutral {
		background: var(--bg-secondary);
		color: var(--text-secondary);
		border: 1px solid var(--border);
	}

	.badge.warn {
		background: #fef3c7;
		color: #92400e;
	}

	.hw-warn {
		font-size: 0.8rem;
		color: #b45309;
		background: #fffbeb;
		border: 1px solid #fde68a;
		border-radius: 6px;
		padding: 10px 14px;
		margin-top: 12px;
		line-height: 1.5;
	}

	@media (prefers-color-scheme: dark) {
		.badge.good {
			background: #14532d;
			color: #86efac;
		}

		.badge.warn {
			background: #78350f;
			color: #fde68a;
		}

		.hw-warn {
			color: #fcd34d;
			background: #451a03;
			border-color: #78350f;
		}
	}

	.model-select {
		text-align: left;
		margin: 16px 0 24px;
	}

	.model-select label {
		display: block;
		font-size: 0.85rem;
		font-weight: 500;
		margin-bottom: 6px;
	}

	.model-select select {
		width: 100%;
		padding: 8px 12px;
		border: 1px solid var(--border);
		border-radius: 6px;
		font-size: 0.9rem;
		background-color: var(--bg-primary);
		color: var(--text-primary);
		color-scheme: light dark;
	}

	.model-select select option {
		background-color: var(--bg-primary);
		color: var(--text-primary);
	}

	.offload-alt {
		margin: 8px 0 0;
		font-size: 0.85rem;
		color: var(--text-secondary);
	}

	.offload-alt .link-btn {
		margin-top: 0;
	}

	/* Progress */
	.progress-info {
		margin: 24px 0;
	}

	.progress-stage {
		font-size: 0.9rem;
		color: var(--text-primary);
		margin-bottom: 8px;
		font-weight: 500;
	}

	.progress-bar-container {
		height: 8px;
		background: var(--bg-secondary);
		border-radius: 4px;
		overflow: hidden;
		margin-bottom: 12px;
	}

	.progress-bar-fill {
		height: 100%;
		background: var(--accent);
		border-radius: 4px;
		transition: width 0.3s ease;
	}

	.progress-details {
		display: flex;
		justify-content: space-between;
		font-size: 0.8rem;
		color: var(--text-secondary);
	}

	.progress-percent {
		font-size: 1.5rem;
		font-weight: 600;
		margin-top: 8px;
		color: var(--text-primary);
	}

	/* Test */
	.loading {
		color: var(--text-secondary);
		font-size: 0.95rem;
	}

	.test-dots {
		display: flex;
		gap: 4px;
		justify-content: center;
		margin: 16px 0;
	}

	.test-dots .dot {
		width: 6px;
		height: 6px;
		border-radius: 50%;
		background: var(--text-secondary);
		animation: bounce 1.2s ease-in-out infinite;
	}

	.test-dots .dot:nth-child(2) {
		animation-delay: 0.15s;
	}

	.test-dots .dot:nth-child(3) {
		animation-delay: 0.3s;
	}

	@keyframes bounce {
		0%,
		60%,
		100% {
			transform: translateY(0);
			opacity: 0.4;
		}
		30% {
			transform: translateY(-4px);
			opacity: 1;
		}
	}

	.test-success blockquote {
		background: var(--bg-secondary);
		border-left: 3px solid var(--accent);
		padding: 12px 16px;
		margin: 16px 0;
		border-radius: 0 6px 6px 0;
		text-align: left;
		font-style: italic;
		color: var(--text-secondary);
	}

	.test-label {
		font-size: 0.85rem;
		color: var(--text-secondary);
		margin-bottom: 4px;
	}

	.check {
		color: var(--success);
		font-weight: 500;
	}

	/* Size overrides of the global .error-box for the wizard layout. */
	.error-box {
		border-radius: 8px;
		padding: 16px;
		margin: 16px 0;
	}

	.error-box p {
		margin: 0 0 12px 0;
	}

	/* Short windows (a maximised window on a 1080p screen is ~950px of
	   content): tighten the vertical rhythm so each step fits without
	   scrolling where it can. */
	@media (max-height: 1000px) {
		.wizard {
			padding: 16px 32px;
		}

		.subtitle {
			margin-bottom: 16px;
		}

		.features {
			margin: 12px 0 16px;
			gap: 10px;
		}

		.choice-btn {
			padding: 10px 16px;
		}

		.hardware-info {
			margin: 12px 0;
			padding: 12px 16px;
		}

		.model-select {
			margin: 8px 0 16px;
		}

		.actions {
			margin-top: 16px;
		}

		.progress-info {
			margin: 16px 0;
		}
	}
</style>
