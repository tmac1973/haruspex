<script lang="ts">
	/**
	 * Model catalog card. Lists every model in the registry with a
	 * Download / Use / Delete action and shows live download progress.
	 * Only mounted in local-inference mode; in remote mode no local
	 * llama-server runs and the catalog is irrelevant.
	 *
	 * The download in progress lives in `stores/downloads.svelte`, not here:
	 * it outlives this card, and a card that forgot it on reopening offered
	 * Download again mid-download. The download error is local. The active model
	 * path is queried fresh from Rust on each refresh — the route also
	 * caches it for the Server card, but that's a separate
	 * `get_active_model_path` call on its own card.
	 */
	import { callRpc } from '#lib/ipc/transport.ts';
	import { downloadProxyArg } from '#lib/models/progress.ts';
	import {
		cancelDownload as cancelActiveDownload,
		getActiveDownload,
		runDownload,
		syncDownloads
	} from '#lib/stores/downloads.svelte.ts';
	import DownloadProgressBar from '#lib/components/settings/DownloadProgressBar.svelte';
	import { onMount } from 'svelte';
	import { restartServerWhenIdle, stopServerNow } from '#lib/stores/llamaServer.svelte.ts';
	import {
		getActiveLocalModelFilename,
		getLegacyModelNoticeDismissed,
		getSettings,
		setActiveLocalModel,
		setLegacyModelNoticeDismissed,
		updateSettings
	} from '#lib/stores/settings.ts';
	import { formatBytes } from '#lib/utils/format.ts';
	import { loggedFallback } from '#lib/debugLog.ts';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import type { ModelInfo } from '#lib/ipc/gen/ModelInfo.ts';
	import { errMessage } from '#lib/utils/error.ts';

	let models = $state<ModelInfo[]>([]);
	let activeModelPath = $state<string | null>(null);
	const active = $derived(getActiveDownload());
	/** The catalogue id downloading, when what downloads is an LLM. */
	const downloading = $derived(active?.key.startsWith('llm:') ? active.key.slice(4) : null);
	let downloadError = $state<string | null>(null);
	let modelsDir = $state('');
	// Whether the "show retired models" section is expanded. Legacy models
	// the user still has on disk show regardless; this reveals the rest
	// (so a deleted legacy model can still be re-downloaded).
	let showLegacy = $state(false);
	let noticeDismissed = $state(getLegacyModelNoticeDismissed());
	let mtpEnabled = $state(getSettings().mtpEnabled);

	// The backend joins with the OS separator, so a Windows path has backslashes.
	const activeFilename = $derived(
		activeModelPath ? activeModelPath.split(/[\\/]/).pop() || null : null
	);
	const currentModels = $derived(models.filter((m) => !m.legacy));
	const legacyModels = $derived(models.filter((m) => m.legacy));
	const downloadedLegacy = $derived(legacyModels.filter((m) => m.downloaded));
	const visibleLegacy = $derived(showLegacy ? legacyModels : downloadedLegacy);
	const hiddenLegacyCount = $derived(legacyModels.length - downloadedLegacy.length);
	// The active model is one that's been retired from the lineup.
	const activeIsLegacy = $derived(legacyModels.some((m) => m.filename === activeFilename));
	// Only the models that actually bundle an MTP head get the toggle — for
	// every other model the flag is never passed, so a control would do
	// nothing but raise questions.
	const activeSupportsMtp = $derived(models.some((m) => m.filename === activeFilename && m.mtp));
	const showLegacyNotice = $derived(activeIsLegacy && !noticeDismissed);

	async function refreshModels() {
		models = await callRpc<ModelInfo[]>('list_models');
		// Pass the user's persisted choice so the "active" badge tracks
		// what they actually picked, not whichever .gguf the OS happens
		// to enumerate first from the models dir.
		activeModelPath = await callRpc<string | null>('get_active_model_path', {
			preferredFilename: getActiveLocalModelFilename() || null
		});
	}

	function activeModelFilename(): string | null {
		return activeFilename;
	}

	function dismissNotice() {
		noticeDismissed = true;
		setLegacyModelNoticeDismissed(true);
	}

	async function downloadModel(modelId: string) {
		downloadError = null;
		try {
			// Model weights are our own egress: they follow the app proxy.
			const modelPath = await runDownload(`llm:${modelId}`, () =>
				callRpc<string>('download_model', { modelId, ...downloadProxyArg() })
			);
			await refreshModels();
			// Auto-start server with the newly downloaded model
			await switchModel(modelPath.split(/[\\/]/).pop()!);
		} catch (e) {
			downloadError = errMessage(e);
		}
	}

	// Model awaiting delete confirmation via ConfirmDialog.
	let pendingDelete = $state<ModelInfo | null>(null);

	const pendingDeleteMessage = $derived.by(() => {
		if (!pendingDelete) return '';
		const base = `${pendingDelete.filename} (${formatBytes(pendingDelete.size_bytes)}) will be removed from disk. You'll have to download it again to use it.`;
		return activeFilename === pendingDelete.filename
			? `${base} The inference server will be stopped first.`
			: base;
	});

	async function removeModel(filename: string) {
		const isActive = activeModelFilename() === filename;
		if (isActive) {
			await stopServerNow();
		}
		await callRpc('delete_model', { filename });
		await refreshModels();
	}

	async function confirmRemoveModel() {
		if (!pendingDelete) return;
		const filename = pendingDelete.filename;
		pendingDelete = null;
		await removeModel(filename);
	}

	async function switchModel(filename: string) {
		const path = `${modelsDir}/${filename}`;
		setActiveLocalModel(path);
		activeModelPath = path;
		// Restart onto the new model — but if a turn is in flight, defer it
		// rather than aborting the response. The "restart queued" banner in
		// InferenceSection then shows it's waiting for inference to finish.
		await restartServerWhenIdle(path, getSettings().contextSize, 'model');
	}

	async function cancelDownload() {
		await cancelActiveDownload();
	}

	// A download that outlived a closed Settings is shown again; the list
	// refreshes when it ends.
	let wasDownloading = false;
	$effect(() => {
		const now = downloading !== null;
		if (wasDownloading && !now) void refreshModels().catch(couldNotList);
		wasDownloading = now;
	});

	const couldNotList = loggedFallback(undefined, 'settings', 'could not list the models');

	onMount(() => {
		void syncDownloads();
		void refreshModels().catch(couldNotList);
		void callRpc<string>('get_models_dir')
			.then((dir) => (modelsDir = dir))
			.catch(loggedFallback(undefined, 'settings', 'could not read the models folder'));
	});
</script>

{#snippet modelCard(model: ModelInfo)}
	<div class="model-card" class:active={activeModelFilename() === model.filename}>
		<div class="model-card-row">
			<div class="model-info">
				<div class="model-name">
					{model.id}
					{#if activeModelFilename() === model.filename}
						<span class="active-badge">active</span>
					{/if}
					{#if model.legacy}
						<span class="legacy-badge">legacy</span>
					{/if}
				</div>
				<div class="model-desc">{model.description}</div>
				<div class="model-size">{formatBytes(model.size_bytes)}</div>
			</div>
			<div class="model-actions">
				{#if model.downloaded}
					{#if activeModelFilename() !== model.filename}
						<button class="btn btn-primary" onclick={() => switchModel(model.filename)}>
							Use
						</button>
					{/if}
					<button
						class="btn btn-danger"
						onclick={() => (pendingDelete = model)}
						title={model.legacy
							? 'Delete this legacy model file (you can re-download it later)'
							: 'Delete model file'}
					>
						Delete
					</button>
				{:else if downloading === model.id}
					<button class="btn btn-small" onclick={cancelDownload}>Cancel</button>
				{:else}
					<button
						class="btn btn-primary"
						onclick={() => downloadModel(model.id)}
						disabled={active !== null}
						title={active ? 'Another download is running.' : undefined}
					>
						Download
					</button>
				{/if}
			</div>
		</div>
		{#if downloading === model.id}
			<DownloadProgressBar progress={active?.progress ?? null} />
		{/if}
	</div>
{/snippet}

<section class="settings-section">
	<h2>Models</h2>
	<p class="hint">Models are stored in: <code>{modelsDir}</code></p>

	{#if activeSupportsMtp}
		<label class="toggle-row">
			<input
				type="checkbox"
				checked={mtpEnabled}
				onchange={() => {
					mtpEnabled = !mtpEnabled;
					updateSettings({ mtpEnabled });
				}}
			/>
			<div>
				<strong>Multi-token prediction</strong>
				<span>
					Predict several tokens at once using this model's built-in draft head, then verify them in
					one pass — faster replies with identical output. Costs a little VRAM, so the largest
					context sizes may no longer fit. Takes effect on the next model restart; turn it off if
					output looks corrupted.
				</span>
			</div>
		</label>
	{/if}

	{#if showLegacyNotice}
		<div class="notice-box">
			<div class="notice-text">
				<strong>The recommended models have changed.</strong>
				Your current model is now a legacy choice — it still works, but newer Unsloth dynamic quants are
				recommended above. Pick one to try it; you can switch back to your legacy model anytime below.
			</div>
			<button class="btn btn-small" onclick={dismissNotice}>Dismiss</button>
		</div>
	{/if}

	<div class="model-list">
		{#each currentModels as model (model.id)}
			{@render modelCard(model)}
		{/each}
	</div>

	{#if legacyModels.length > 0}
		<div class="legacy-section">
			<div class="legacy-header">
				<span class="legacy-title">Legacy models</span>
				{#if hiddenLegacyCount > 0}
					<button class="btn btn-small" onclick={() => (showLegacy = !showLegacy)}>
						{showLegacy ? 'Hide' : `Show ${hiddenLegacyCount} more`}
					</button>
				{/if}
			</div>
			<p class="hint">
				Retired from the recommended lineup. Kept so you can keep using one you already have or
				re-download it; not suggested for new setups.
			</p>
			<div class="model-list">
				{#each visibleLegacy as model (model.id)}
					{@render modelCard(model)}
				{/each}
			</div>
		</div>
	{/if}

	{#if downloadError}
		<div class="error-box">{downloadError}</div>
	{/if}
</section>

<ConfirmDialog
	open={pendingDelete !== null}
	title="Delete model?"
	message={pendingDeleteMessage}
	confirmLabel="Delete model"
	onconfirm={confirmRemoveModel}
	oncancel={() => (pendingDelete = null)}
/>

<style>
	.hint {
		margin: 0 0 12px 0;
	}
	code {
		background: var(--bg-secondary);
		padding: 2px 6px;
		border-radius: 3px;
		font-size: 0.8rem;
	}
	.model-list {
		display: flex;
		flex-direction: column;
		gap: 12px;
	}
	.model-card {
		display: flex;
		flex-direction: column;
		gap: 12px;
		padding: 16px;
		border-radius: 8px;
		background: var(--bg-secondary);
		border: 1px solid var(--border);
	}
	.model-card-row {
		display: flex;
		justify-content: space-between;
		align-items: center;
	}
	.model-card.active {
		border-color: var(--accent);
	}
	.model-info {
		flex: 1;
	}
	.model-name {
		display: flex;
		align-items: center;
		gap: 8px;
		font-weight: 500;
		color: var(--text-primary);
		font-family: ui-monospace, 'SF Mono', Menlo, Consolas, monospace;
		font-size: 0.9rem;
	}
	.active-badge {
		font-size: 0.7rem;
		background: var(--accent);
		color: var(--accent-contrast);
		padding: 2px 6px;
		border-radius: 3px;
		text-transform: uppercase;
		letter-spacing: 0.5px;
	}
	.legacy-badge {
		font-size: 0.7rem;
		background: var(--bg-primary);
		color: var(--text-muted);
		border: 1px solid var(--border);
		padding: 2px 6px;
		border-radius: 3px;
		text-transform: uppercase;
		letter-spacing: 0.5px;
	}
	.notice-box {
		display: flex;
		align-items: flex-start;
		gap: 12px;
		margin-bottom: 16px;
		padding: 12px 14px;
		background: var(--bg-secondary);
		border: 1px solid var(--accent);
		border-radius: 8px;
	}
	.notice-text {
		flex: 1;
		font-size: 0.85rem;
		color: var(--text-secondary);
		line-height: 1.5;
	}
	.notice-text strong {
		color: var(--text-primary);
	}
	.legacy-section {
		margin-top: 24px;
		padding-top: 16px;
		border-top: 1px solid var(--border);
	}
	.legacy-header {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 12px;
	}
	.legacy-title {
		font-size: 0.95rem;
		font-weight: 500;
		color: var(--text-primary);
	}
	.legacy-section .hint {
		margin-top: 6px;
	}
	.model-desc {
		font-size: 0.85rem;
		color: var(--text-secondary);
		margin-top: 4px;
	}
	.model-size {
		font-size: 0.8rem;
		color: var(--text-muted);
		margin-top: 4px;
	}
	.model-actions {
		display: flex;
		gap: 8px;
		align-items: center;
	}
	/* Spacing override of the global .error-box. */
	.error-box {
		margin-top: 12px;
	}
</style>
