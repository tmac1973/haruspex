<script lang="ts">
	/**
	 * Dedicated settings form for the OpenRouter cloud backend. Unlike the
	 * generic InferenceBackendForm (which probes via Rust), this fetches the
	 * OpenRouter model catalog directly from `GET /api/v1/models` and the key
	 * status from `GET /api/v1/key` — both plain `fetch()` since OpenRouter is
	 * CORS-open and the Rust probe would 404/429 against it.
	 */
	import { untrack } from 'svelte';
	import { isTauriRuntime } from '#lib/ipc/transport.ts';
	import type { InferenceBackendConfig } from '#lib/stores/settings.ts';
	import { choiceOf, choiceOptions, reasoningOfChoice } from '#lib/inference/modelReasoning.ts';
	import { openRouterReasoningCaps } from '#lib/inference/openrouterReasoning.ts';
	import { toolchestKeyFor } from '#lib/toolchest/models.ts';
	import {
		getOpenRouterCatalog,
		refreshOpenRouterCatalog
	} from '#lib/stores/openrouterCatalog.svelte.ts';
	import {
		fetchOpenRouterKeyStatus,
		FREE_MODEL_RPM,
		FREE_MODEL_NO_CREDITS_RPD,
		FREE_MODEL_HAS_CREDITS_RPD,
		isOpenRouterVisionCapable,
		OPENROUTER_BASE_URL,
		openRouterModelCaps,
		pickOpenRouterModel,
		type OpenRouterModel,
		type OpenRouterKeyStatus
	} from '#lib/openrouter.ts';
	import OpenRouterModelPicker from '#lib/components/settings/OpenRouterModelPicker.svelte';
	import ApiKeyPicker from '#lib/components/settings/ApiKeyPicker.svelte';
	import { modelFacts, serverKeyId, withFacts, withServerKey } from '#lib/stores/savedServers.ts';
	import ToggleField from '#lib/components/ToggleField.svelte';
	import { errMessage } from '#lib/utils/error.ts';

	interface Props {
		config: InferenceBackendConfig;
		onConfigChange: (next: InferenceBackendConfig) => void;
	}

	let { config, onConfigChange }: Props = $props();

	// OpenRouter's key and each model's context and vision live in its hidden
	// saved-server entry, like any other server's.
	const apiKeyId = $derived(serverKeyId(config, OPENROUTER_BASE_URL));
	let modelId = $state(untrack(() => config.remoteModelId));
	const facts = $derived(modelFacts(config, OPENROUTER_BASE_URL, modelId));
	const catalog = $derived(getOpenRouterCatalog());
	let keyStatus = $state<OpenRouterKeyStatus | null>(untrack(() => config.openrouterKeyStatus));
	let loading = $state(false);
	let keyLoading = $state(false);
	let error = $state<string | null>(null);
	let toolsOnly = $state(false);

	const selectedModel = $derived(catalog?.find((m) => m.id === modelId) ?? null);

	function commit(partial: Partial<InferenceBackendConfig>) {
		onConfigChange({ ...config, ...partial });
	}

	async function loadCatalog() {
		loading = true;
		error = null;
		try {
			const models = await refreshOpenRouterCatalog();
			// Default to openrouter/auto on first load, or keep the last-used model.
			modelId = pickOpenRouterModel(models, modelId);
			onConfigChange({
				...withModelFacts(
					config,
					models.find((m) => m.id === modelId)
				),
				remoteModelId: modelId
			});
		} catch (e) {
			error = errMessage(e);
		} finally {
			loading = false;
		}
	}

	/**
	 * `cfg` with the model card's context, vision and reasoning levels saved
	 * for `m`. They count as an automatic probe, so a size typed by hand for
	 * this model is kept. The levels let core, which has no catalog, send the
	 * model's effort.
	 */
	function withModelFacts(
		cfg: InferenceBackendConfig,
		m: OpenRouterModel | undefined
	): InferenceBackendConfig {
		if (!m) return cfg;
		const caps = { ...openRouterModelCaps(m), reasoningCaps: openRouterReasoningCaps(m) };
		return withFacts(cfg, OPENROUTER_BASE_URL, m.id, caps, 'auto-probe');
	}

	async function testKey() {
		// In a browser, a reference the computer Haruspex runs on swaps for the key.
		const resolvedKey = await toolchestKeyFor(apiKeyId ?? null);
		if (!resolvedKey) {
			error = 'Select an API key first.';
			return;
		}
		keyLoading = true;
		error = null;
		try {
			const status = await fetchOpenRouterKeyStatus(resolvedKey);
			keyStatus = status;
			commit({
				openrouterKeyStatus: status,
				openrouterKeyStatusAt: Date.now()
			});
		} catch (e) {
			error = errMessage(e);
		} finally {
			keyLoading = false;
		}
	}

	function onModelSelect(id: string) {
		modelId = id;
		const m = catalog?.find((x) => x.id === id);
		onConfigChange({ ...withModelFacts(config, m), remoteModelId: id });
	}

	function onContextChange(val: string) {
		const parsed = parseInt(val, 10);
		if (!Number.isNaN(parsed) && parsed > 0) {
			onConfigChange(
				withFacts(config, OPENROUTER_BASE_URL, modelId, { contextSize: parsed }, 'manual')
			);
		}
	}

	function onVisionToggle(val: boolean) {
		onConfigChange(withFacts(config, OPENROUTER_BASE_URL, modelId, { vision: val }, 'manual'));
	}

	/** This model's own reasoning choice, kept with it like its context size. */
	function onReasoningChange(value: string) {
		onConfigChange(
			withFacts(config, OPENROUTER_BASE_URL, modelId, reasoningOfChoice(value), 'manual')
		);
	}

	function onApiKeySelect(id: string | null) {
		onConfigChange(withServerKey(config, OPENROUTER_BASE_URL, id));
	}

	function onParallelToggle(val: boolean) {
		commit({ allowParallelInference: val });
	}

	const freeDailyLimit = $derived(
		keyStatus?.is_free_tier ? FREE_MODEL_NO_CREDITS_RPD : FREE_MODEL_HAS_CREDITS_RPD
	);
</script>

<div class="or-form">
	<p class="privacy-warning">
		<strong>Cloud backend.</strong> Your prompts and the model's responses leave your device and go to
		OpenRouter's servers. This is different from the local and self-hosted remote modes where everything
		stays on your machine.
	</p>

	<div class="field">
		<label for="or-api-key">API Key</label>
		<ApiKeyPicker selectedId={apiKeyId} onSelect={onApiKeySelect} />
		<div class="hint-row">
			<p class="hint">
				Create a key at
				<a href="https://openrouter.ai/keys" target="_blank" rel="noopener">openrouter.ai/keys</a>.
				Managed in Settings → API keys.
			</p>
			{#if isTauriRuntime()}
				<button class="btn btn-small" onclick={testKey} disabled={keyLoading || !apiKeyId}>
					{keyLoading ? 'Checking…' : 'Test key'}
				</button>
			{/if}
		</div>
	</div>

	{#if keyStatus}
		<div class="credits-badge">
			{#if keyStatus.limit !== null}
				<span>Credits remaining: {keyStatus.limit_remaining ?? '?'}/{keyStatus.limit}</span>
			{:else}
				<span>Credits used: ${keyStatus.usage_monthly.toFixed(2)} this month</span>
			{/if}
			{#if keyStatus.is_free_tier}
				<span class="free-tier">
					Free tier — {FREE_MODEL_RPM} RPM, {freeDailyLimit} RPD for <code>:free</code> models.
				</span>
			{/if}
		</div>
	{/if}

	<div class="field">
		<label for="or-model">Model</label>
		<div class="model-row">
			{#if catalog}
				<OpenRouterModelPicker
					models={catalog}
					selectedId={modelId}
					onSelect={onModelSelect}
					{toolsOnly}
				/>
			{:else}
				<p class="hint">Load the catalog to pick a model.</p>
			{/if}
			<button class="btn btn-small" onclick={() => loadCatalog()} disabled={loading}>
				{loading ? 'Loading…' : catalog ? 'Refresh' : 'Load models'}
			</button>
		</div>
		<label class="toggle-row small">
			<input type="checkbox" bind:checked={toolsOnly} />
			<span>Only show models that support tool calling (needed for the agent loop)</span>
		</label>
	</div>

	{#if selectedModel?.reasoning}
		{@const choice = choiceOf(facts)}
		<div class="field">
			<label for="or-effort">Reasoning</label>
			<select
				id="or-effort"
				value={choice}
				onchange={(e) => onReasoningChange((e.target as HTMLSelectElement).value)}
				title="Model defaults follows Settings → Inference → Model defaults. A job, Code session or Think toggle can still choose for itself."
			>
				{#each choiceOptions(selectedModel.reasoning.supported_efforts, choice, !selectedModel.reasoning.mandatory) as o (o.value)}
					<option value={o.value}>{o.label}</option>
				{/each}
			</select>
			<p class="hint">
				How this model reasons; its own default is {selectedModel.reasoning.default_effort}.
				{#if selectedModel.reasoning.mandatory}It can't stop reasoning.{/if}
			</p>
		</div>
	{/if}

	<div class="field">
		<label for="or-ctx">Context size (tokens)</label>
		<input
			id="or-ctx"
			type="number"
			min="512"
			step="512"
			placeholder="e.g. 128000"
			value={facts?.contextSize ?? selectedModel?.context_length ?? ''}
			oninput={(e) => onContextChange((e.target as HTMLInputElement).value)}
		/>
		<p class="hint">
			Auto-filled from the model card. Haruspex uses this to decide when to compact long
			conversations.
		</p>
	</div>

	<div class="field">
		<ToggleField
			checked={facts?.vision === true}
			onchange={onVisionToggle}
			title="This model supports vision (image input)"
			description={selectedModel && isOpenRouterVisionCapable(selectedModel)
				? "Detected from the model's input modalities."
				: 'Auto-detected; override only if you know the model is multimodal.'}
		/>
	</div>

	<div class="field">
		<ToggleField
			checked={config.allowParallelInference}
			onchange={onParallelToggle}
			title="Allow parallel inference"
			description="OpenRouter is a hosted API and handles concurrent requests. On by default; turn off only if you want chat and job turns serialized."
		/>
	</div>

	{#if error}
		<p class="error-box">✗ {error}</p>
	{/if}
</div>

<style>
	.or-form {
		display: flex;
		flex-direction: column;
		gap: 14px;
	}

	.privacy-warning {
		padding: 8px 12px;
		border: 1px solid var(--error-border);
		border-radius: 6px;
		background: color-mix(in srgb, var(--error-bg) 60%, transparent);
		font-size: 0.8rem;
		color: var(--text-primary);
		margin: 0;
	}

	.hint-row {
		display: flex;
		justify-content: space-between;
		align-items: center;
		gap: 8px;
	}

	.credits-badge {
		padding: 8px 12px;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-secondary);
		font-size: 0.8rem;
		display: flex;
		flex-direction: column;
		gap: 2px;
	}

	.free-tier {
		font-size: 0.75rem;
		color: var(--text-secondary);
	}

	.free-tier code {
		font-size: 0.72rem;
	}

	.model-row {
		display: flex;
		gap: 8px;
		align-items: stretch;
	}

	.model-row > :first-child {
		flex: 1;
	}

	.toggle-row.small {
		font-size: 0.78rem;
		color: var(--text-secondary);
		align-items: center;
		margin-top: 4px;
	}
</style>
