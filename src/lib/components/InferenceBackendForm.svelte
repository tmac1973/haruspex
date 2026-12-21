<script lang="ts">
	/**
	 * Reusable form for configuring a remote inference backend — a
	 * URL + optional API key + test-connection button that probes the
	 * server, detects its shape (llama-toolchest / llama-server /
	 * OpenAI-compat / Ollama), populates a model dropdown, and surfaces
	 * detected context size + vision capability. Used both in the
	 * Settings page (for post-setup reconfiguration) and the first-run
	 * wizard (for choosing remote as the initial backend) — same
	 * probe flow either way, so factoring it out keeps the two call
	 * sites in sync.
	 */
	import { untrack } from 'svelte';
	import type { InferenceBackendConfig, InferenceBackendKind } from '#lib/stores/settings.ts';
	import {
		backendLabel,
		pickProbedModel,
		listsNoModels,
		probeInferenceServer,
		probedModelCaps,
		type NormalizedModel,
		type ProbeResult
	} from '#lib/inferenceProbe.ts';
	import { isOpenRouterUrl } from '#lib/openrouter.ts';
	import {
		findServer,
		lastUsedModel,
		listServers,
		modelFacts,
		serverKeyId,
		serverLabel,
		withFacts,
		withListedModels,
		withServer,
		withServerKey
	} from '#lib/stores/savedServers.ts';
	import ApiKeyPicker from '#lib/components/settings/ApiKeyPicker.svelte';
	import ToggleField from '#lib/components/ToggleField.svelte';
	import { errMessage } from '#lib/utils/error.ts';

	interface Props {
		config: InferenceBackendConfig;
		onConfigChange: (next: InferenceBackendConfig) => void;
	}

	let { config, onConfigChange }: Props = $props();

	// The URL being edited and the model chosen are the form's own; the saved
	// servers (their keys, and each model's context and vision) are read from
	// `config.remoteServers` and changed through `#lib/stores/savedServers.ts`,
	// committed with the rest of the config.
	let baseUrl = $state(untrack(() => config.remoteBaseUrl));
	let apiKey = $state(untrack(() => config.remoteApiKey));
	let modelId = $state(untrack(() => config.remoteModelId));
	/** A key picked for a URL not saved yet; saved with it on Probe. */
	let pendingKeyId = $state<string | null>(null);

	const servers = $derived(listServers(config).filter((s) => !isOpenRouterUrl(s.url)));
	const savedServer = $derived(findServer(config, baseUrl));
	const apiKeyId = $derived(savedServer ? savedServer.apiKeyId : pendingKeyId);
	const facts = $derived(modelFacts(config, baseUrl, modelId));
	const contextSize = $derived(facts?.contextSize ?? '');
	const vision = $derived(facts?.vision ?? null);

	let probing = $state(false);
	let probeError = $state<string | null>(null);
	let probeResult = $state<ProbeResult | null>(null);
	// Track whether the detected context size came from the probe —
	// drives whether the manual-entry field is editable or readonly.
	let contextDetected = $derived(
		probeResult?.default_context_size !== null && probeResult?.default_context_size !== undefined
	);
	/** The probed models, else the models saved for this server. */
	const modelChoices = $derived(
		probeResult && probeResult.models.length > 0
			? probeResult.models.map((m) => ({
					id: m.id,
					label: `${m.display_name}${m.loaded === false ? ' (not loaded)' : ''}`
				}))
			: Object.keys(savedServer?.models ?? {})
					.sort((a, b) => a.localeCompare(b))
					.map((id) => ({ id, label: id }))
	);
	/** The probed server has no model list, so the model ID is typed. */
	const typedModel = $derived(probeResult !== null && listsNoModels(probeResult));
	let visionDetected = $derived(
		probeResult?.models.some((m) => m.id === modelId && m.vision_supported !== null) ?? false
	);

	// The Server URL picker lists the saved servers (OpenRouter has its own
	// backend option) and "Another server…", which shows a field for a URL
	// not saved yet. A probe that reaches it saves it.
	const OTHER = '__other__';
	const selectedUrl = $derived(savedServer?.url ?? OTHER);

	// Settings → Inference → Saved servers can remove the active server, so
	// follow an active URL changed outside this form.
	let seenUrl = untrack(() => config.remoteBaseUrl);
	// Saved servers' Use changes the model too.
	$effect(() => {
		const id = config.remoteModelId;
		if (untrack(() => modelId) !== id) modelId = id;
	});
	$effect(() => {
		const url = config.remoteBaseUrl;
		if (url === seenUrl) return;
		seenUrl = url;
		if (untrack(() => baseUrl) === url) return;
		baseUrl = url;
		probeResult = null;
		probeError = null;
	});

	/** `cfg` with the server at `url` saved, carrying a key picked before it was. */
	function saveServer(cfg: InferenceBackendConfig, url: string): InferenceBackendConfig {
		let next = withServer(cfg, url);
		if (pendingKeyId && !serverKeyId(next, url)) next = withServerKey(next, url, pendingKeyId);
		pendingKeyId = null;
		return next;
	}

	function commit(partial: Partial<InferenceBackendConfig>) {
		onConfigChange({ ...config, ...partial });
	}

	// Per-model capability fields to persist alongside a probe / model
	// switch. Sampling + reasoning are only ever populated by llama-toolchest;
	// for other backends they're null, which also correctly clears any stale
	// toolchest caps when the user re-probes a different server. The parallel
	// slot count auto-sets the parallel-inference toggle — but only for
	// toolchest, since other backends don't report it and we must not clobber
	// the user's manual choice.
	function capabilityCommit(
		m: NormalizedModel | undefined,
		kind: InferenceBackendKind
	): Partial<InferenceBackendConfig> {
		const partial: Partial<InferenceBackendConfig> = {
			remoteSampling: m?.sampling ?? null,
			remoteReasoning: m?.reasoning ?? null,
			remoteParallel: m?.parallel ?? null
		};
		if (kind === 'llama-toolchest' && typeof m?.parallel === 'number') {
			partial.allowParallelInference = m.parallel > 1;
		}
		return partial;
	}

	// --- "Detected capabilities" readout (llama-toolchest only) ----------
	// Driven off the persisted `config` so it survives a settings reload, not
	// just the moment after a probe.
	const activeFacts = $derived(modelFacts(config, config.remoteBaseUrl, config.remoteModelId));
	const activeContextSize = $derived(activeFacts?.contextSize ?? null);
	const activeVision = $derived(activeFacts?.vision ?? null);
	let showCaps = $derived(
		config.remoteBackendKind === 'llama-toolchest' &&
			(config.remoteReasoning !== null || config.remoteSampling !== null)
	);

	function reasoningSummary(r: InferenceBackendConfig['remoteReasoning']): string {
		if (!r) return 'unknown';
		if (!r.supported) return 'not supported';
		if (r.toggle === 'chat_template_kwargs' && r.kwarg) {
			return `${r.kwarg} · ${r.default_enabled ? 'on' : 'off'} by default`;
		}
		return r.toggle;
	}

	function samplingSummary(s: InferenceBackendConfig['remoteSampling']): string {
		if (!s) return 'not reported';
		const label = s.source === 'readme' ? 'README recommendation' : (s.source ?? 'recommended');
		const n = s.presets.length;
		return `${label} · ${n} preset${n === 1 ? '' : 's'}`;
	}

	function selectUrl(url: string) {
		if (url === OTHER) {
			baseUrl = '';
			probeResult = null;
			probeError = null;
			return;
		}
		baseUrl = url;
		// Switching servers invalidates the previous probe's result.
		probeResult = null;
		probeError = null;
		// Keep the model when the server has it saved, else take its last used one.
		const server = findServer(config, url);
		const keep = !server || modelId in server.models;
		const nextModel = keep ? modelId : (lastUsedModel(server) ?? modelId);
		modelId = nextModel;
		commit({ remoteBaseUrl: url, remoteModelId: nextModel });
	}

	async function testConnection() {
		probing = true;
		probeError = null;
		try {
			const result = await probeInferenceServer(baseUrl, apiKeyId, apiKey);
			probeResult = result;
			// Pick a sensible default model: prefer the current selection if
			// it's still in the list, otherwise take the first loaded model,
			// otherwise the first model overall.
			const pick = pickProbedModel(result.models, modelId);
			if (pick) {
				modelId = pick.id;
			} else if (
				listsNoModels(result) &&
				!(modelId in (findServer(config, result.base_url)?.models ?? {}))
			) {
				// Another server's model means nothing here.
				modelId = '';
			}
			const selectedModel = result.models.find((m) => m.id === modelId);
			const caps = probedModelCaps(selectedModel);
			// A successful probe means this URL is a working server: save it
			// under the normalized URL the probe returned (the Rust side may
			// have stripped a trailing slash or /v1), so list consumers like
			// the Jobs tab see it without an explicit "Add". A pressed Probe
			// replaces a context or vision typed by hand; nothing it didn't
			// learn is cleared.
			let next = saveServer(config, result.base_url);
			next = withListedModels(
				next,
				result.base_url,
				result.models.map((m) => ({ id: m.id, facts: probedModelCaps(m) }))
			);
			next = withFacts(
				next,
				result.base_url,
				modelId,
				{
					contextSize: caps.contextSize ?? result.default_context_size ?? null,
					vision: caps.vision,
					reasoningCaps: caps.reasoningCaps
				},
				'pressed-probe'
			);
			baseUrl = result.base_url;
			onConfigChange({
				...next,
				remoteBaseUrl: result.base_url,
				remoteApiKey: apiKey,
				remoteModelId: modelId,
				remoteBackendKind: result.kind,
				remoteEngine: result.engine ?? null,
				...capabilityCommit(selectedModel, result.kind)
			});
		} catch (e) {
			probeError = errMessage(e);
			probeResult = null;
		} finally {
			probing = false;
		}
	}

	function onModelChange(newId: string) {
		modelId = newId;
		// The newly selected model's own context and vision, when the probe
		// reported them, are saved; a value typed by hand for it is kept.
		const m = probeResult?.models.find((x) => x.id === newId);
		// A saved model picked before a probe: its saved facts stand.
		if (!m) {
			commit({ remoteModelId: newId });
			return;
		}
		const caps = probedModelCaps(m);
		onConfigChange({
			...withFacts(config, baseUrl, newId, caps, 'auto-probe'),
			remoteModelId: newId,
			...capabilityCommit(m, probeResult?.kind ?? null)
		});
	}

	/** A model ID typed for a server with no model list: saved for it as typed. */
	function onModelTyped(val: string) {
		const id = val.trim();
		modelId = id;
		onConfigChange({ ...withFacts(config, baseUrl, id, {}, 'manual'), remoteModelId: id });
	}

	function onContextChange(val: string) {
		const parsed = parseInt(val, 10);
		const size = !Number.isNaN(parsed) && parsed > 0 ? parsed : null;
		onConfigChange(withFacts(config, baseUrl, modelId, { contextSize: size }, 'manual'));
	}

	function onVisionToggle(val: boolean) {
		onConfigChange(withFacts(config, baseUrl, modelId, { vision: val }, 'manual'));
	}

	function onKeySelect(id: string | null) {
		if (savedServer) onConfigChange(withServerKey(config, baseUrl, id));
		else pendingKeyId = id;
	}
</script>

<div class="inference-form">
	<div class="field">
		<label for={savedServer ? 'inf-server' : 'inf-base-url'}>Server URL</label>
		{#if servers.length > 0}
			<select
				id="inf-server"
				class="url-select"
				aria-label="Saved server URLs"
				value={selectedUrl}
				onchange={(e) => selectUrl((e.target as HTMLSelectElement).value)}
			>
				{#each servers as s (s.url)}
					<option value={s.url}>{s.name.trim() ? `${serverLabel(s)} — ${s.url}` : s.url}</option>
				{/each}
				<option value={OTHER}>Another server…</option>
			</select>
		{/if}
		{#if !savedServer}
			<input
				id="inf-base-url"
				type="text"
				placeholder="http://localhost:8080"
				bind:value={baseUrl}
				onblur={() => commit({ remoteBaseUrl: baseUrl })}
			/>
		{/if}
		<p class="hint">
			The base URL of your inference server. Examples:
			<code>http://localhost:11434</code> (Ollama),
			<code>http://localhost:1234</code> (LM Studio),
			<code>http://10.0.0.5:8080</code> (llama-server or llama-toolchest),
			<code>https://bedrock-runtime.us-west-2.amazonaws.com</code> (Amazon Bedrock),
			<code>https://api.anthropic.com</code> (Anthropic).
		</p>
	</div>

	<div class="field">
		<label for="inf-api-key">API Key</label>
		<ApiKeyPicker selectedId={apiKeyId} onSelect={onKeySelect} />
		<p class="hint" title="Sent as Authorization: Bearer …, or as x-api-key to the Anthropic API.">
			Only needed for servers that require authentication. Managed in Settings → API keys.
		</p>
	</div>

	<div class="test-row">
		<button class="btn btn-primary" onclick={testConnection} disabled={probing || !baseUrl}>
			{probing ? 'Probing…' : 'Probe connection'}
		</button>
		{#if probeResult}
			<span class="probe-status detected">
				✓ Detected: {backendLabel(probeResult.kind, probeResult.engine)} — {probeResult.notes}
			</span>
		{/if}
		{#if probeError}
			<span class="probe-status error-text">✗ {probeError}</span>
		{/if}
	</div>

	{#if modelChoices.length > 0 || typedModel}
		<div class="field">
			<label for="inf-model">Model</label>
			{#if typedModel}
				<input
					id="inf-model"
					type="text"
					placeholder="Model ID"
					value={modelId}
					onchange={(e) => onModelTyped((e.target as HTMLInputElement).value)}
				/>
				<p class="hint">This server lists no models, so type the ID of the one to use.</p>
			{:else}
				<select
					id="inf-model"
					value={modelId}
					onchange={(e) => onModelChange((e.target as HTMLSelectElement).value)}
				>
					{#each modelChoices as m (m.id)}
						<option value={m.id}>{m.label}</option>
					{/each}
				</select>
			{/if}
		</div>

		<div class="field">
			<label for="inf-ctx">Context size (tokens)</label>
			<input
				id="inf-ctx"
				type="number"
				min="512"
				step="512"
				placeholder="e.g. 32768"
				value={contextSize}
				oninput={(e) => onContextChange((e.target as HTMLInputElement).value)}
				readonly={contextDetected}
			/>
			<p class="hint">
				{#if contextDetected}
					Detected from the server. Haruspex uses this value to decide when to compact long
					conversations.
				{:else}
					Not detected — enter the max context length your selected model supports. This sets when
					Haruspex compacts long conversations.
				{/if}
			</p>
		</div>

		<div class="field">
			<ToggleField
				checked={vision === true}
				onchange={onVisionToggle}
				title="This model supports vision (image input)"
				description={visionDetected
					? 'Detected automatically from the backend.'
					: "Haruspex couldn't auto-detect. Only enable if you know your model is multimodal — sending images to a text-only model will error."}
			/>
		</div>

		<div class="field">
			<ToggleField
				checked={config.allowParallelInference}
				onchange={(val) => commit({ allowParallelInference: val })}
				title="Allow parallel inference"
			>
				Skip the app's request queue and let chat + job turns run concurrently against this server.
				Only enable if the server supports concurrent requests — e.g. vLLM, llama-server launched
				with <code>-np N</code>, or hosted APIs. For single-slot servers leave this off so a queued
				turn shows a "waiting" indicator instead of silently blocking.
			</ToggleField>
		</div>
	{/if}

	{#if showCaps}
		<div class="caps">
			<div class="caps-title">
				Detected capabilities <span>
					{backendLabel(config.remoteBackendKind, config.remoteEngine ?? null)}
				</span>
			</div>
			<dl class="caps-grid">
				{#if config.remoteReasoning}
					<dt>Reasoning</dt>
					<dd>{reasoningSummary(config.remoteReasoning)}</dd>
				{/if}
				{#if config.remoteSampling}
					<dt>Sampling</dt>
					<dd>{samplingSummary(config.remoteSampling)}</dd>
				{/if}
				{#if config.remoteParallel !== null}
					<dt>Parallel</dt>
					<dd>{config.remoteParallel} slot{config.remoteParallel === 1 ? '' : 's'}</dd>
				{/if}
				{#if activeContextSize !== null}
					<dt>Context</dt>
					<dd>{activeContextSize.toLocaleString()} tokens / request</dd>
				{/if}
				{#if activeVision !== null}
					<dt>Vision</dt>
					<dd>{activeVision ? 'supported' : 'not supported'}</dd>
				{/if}
			</dl>
			<p class="hint">
				Discovered from the server and applied automatically — sampling and reasoning come from the
				model's recommendations, not Haruspex's built-in defaults.
			</p>
		</div>
	{/if}
</div>

<style>
	.inference-form {
		display: flex;
		flex-direction: column;
		gap: 16px;
	}

	.field input[readonly] {
		opacity: 0.7;
	}

	.caps {
		border: 1px solid var(--border);
		border-radius: 8px;
		padding: 12px 14px;
		background: var(--bg-secondary);
	}

	.caps-title {
		font-size: 0.85rem;
		font-weight: 600;
		margin-bottom: 8px;
	}

	.caps-title span {
		font-size: 0.68rem;
		font-weight: 500;
		text-transform: uppercase;
		letter-spacing: 0.03em;
		color: var(--text-secondary);
		border: 1px solid var(--border);
		border-radius: 4px;
		padding: 1px 6px;
		margin-left: 6px;
		vertical-align: middle;
	}

	.caps-grid {
		display: grid;
		grid-template-columns: max-content 1fr;
		gap: 4px 16px;
		margin: 0;
	}

	.caps-grid dt {
		font-size: 0.8rem;
		color: var(--text-secondary);
	}

	.caps-grid dd {
		font-size: 0.8rem;
		margin: 0;
		font-variant-numeric: tabular-nums;
	}

	.caps .hint {
		margin-top: 10px;
	}

	.url-select + input {
		margin-top: 6px;
	}

	.test-row {
		display: flex;
		align-items: center;
		gap: 12px;
		flex-wrap: wrap;
	}

	.probe-status {
		font-size: 0.82rem;
	}

	.probe-status.detected {
		color: var(--success);
	}
</style>
