<script lang="ts">
	import { probeInferenceServer, pickProbedModel, probedModelCaps } from '#lib/inferenceProbe.ts';
	import type { NormalizedModel } from '#lib/inferenceProbe.ts';
	import {
		OPENROUTER_BASE_URL,
		openRouterModelCaps,
		pickOpenRouterModel,
		type OpenRouterModel
	} from '#lib/openrouter.ts';
	import {
		defaultSourceForCaps,
		describeSamplingProfile,
		type SamplingSource
	} from '#lib/agent/jobs/modelAdvanced.ts';
	import {
		isOpenRouterUrl,
		type JobModelForm,
		type ModelSource
	} from '#lib/agent/jobs/jobModelForm.ts';
	import OpenRouterModelPicker from '#lib/components/settings/OpenRouterModelPicker.svelte';
	import ApiKeyPicker from '#lib/components/settings/ApiKeyPicker.svelte';
	import ModeSelector from '#lib/components/ModeSelector.svelte';
	import Disclosure from '#lib/components/Disclosure.svelte';
	import {
		getLiveSettings,
		getSettings,
		recordFacts,
		recordListedModels,
		turnReasoning
	} from '#lib/stores/settings.ts';
	import type { SavedModelFacts } from '#lib/stores/settings.ts';
	import {
		findServer,
		lastUsedModel,
		listServers,
		modelFacts,
		serverLabel
	} from '#lib/stores/savedServers.ts';
	import {
		getOpenRouterCatalog,
		refreshOpenRouterCatalog
	} from '#lib/stores/openrouterCatalog.svelte.ts';
	import { KNOWN_EFFORT_LEVELS, resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
	import { errMessage } from '#lib/utils/error.ts';

	// Where a job's model calls go, and how it behaves: the server, model,
	// context and vision, plus reasoning and sampling. Used for a job's own
	// model (JobEditor) and for each stage of a chain (guided planning).
	let {
		form = $bindable(),
		name,
		allowSettings = true,
		settingsLabel,
		noneOption,
		none = $bindable(false),
		showAdvanced = true
	}: {
		form: JobModelForm;
		/** The source radio group's name; unique per instance on a page. */
		name: string;
		/** Offer "Settings model". */
		allowSettings?: boolean;
		/** The Settings option's wording, when "(default)" would be wrong. */
		settingsLabel?: { title: string; description: string };
		/** Show the reasoning and sampling section; off where the caller can't honour it. */
		showAdvanced?: boolean;
		/** Offer a last "no model" option, with this wording. */
		noneOption?: { title: string; description: string };
		/** Whether that option is picked; the form is kept for when it isn't. */
		none?: boolean;
	} = $props();

	// Transient: what the last probe or catalog load found. Never saved.
	let probedModels = $state<NormalizedModel[]>([]);
	let probing = $state(false);
	let probeError = $state<string | null>(null);
	let probeNote = $state<string | null>(null);
	/** The one context size llama-server reports for all its models. */
	let probedDefaultContext = $state<number | null>(null);
	// Seeded from the Settings cache so the picker has data immediately when
	// the user already loaded models there.
	let orCatalog = $state<OpenRouterModel[] | null>(
		form.source === 'openrouter' ? getOpenRouterCatalog() : null
	);
	let orLoading = $state(false);
	let orError = $state<string | null>(null);

	const sourceOptions = $derived(
		(
			[
				{
					value: 'settings',
					title: settingsLabel?.title ?? 'Settings model (default)',
					description:
						settingsLabel?.description ??
						'Uses whatever backend Settings has active (local or remote).'
				},
				{
					value: 'remote',
					title: 'Remote server',
					description: 'One of your saved servers, or another OpenAI-compatible one.'
				},
				{
					value: 'openrouter',
					title: 'OpenRouter (cloud)',
					description: 'A specific OpenRouter model — prompts leave your device.'
				}
			] satisfies { value: ModelSource; title: string; description: string }[]
		)
			.filter((o) => allowSettings || o.value !== 'settings')
			.map((o): { value: ModelSource | 'none'; title: string; description: string } => o)
			.concat(noneOption ? [{ value: 'none', ...noneOption }] : [])
	);

	function choose(next: ModelSource | 'none') {
		none = next === 'none';
		if (next !== 'none') setSource(next);
	}

	// The saved servers (Settings → Inference → Saved servers), plus this
	// form's own URL when it isn't saved, so a job shows it even after it was
	// removed. OpenRouter has its own source.
	const inf = $derived(getLiveSettings().inferenceBackend);
	const remote = $derived(form.source === 'remote');
	const savedServer = $derived(remote ? findServer(inf, form.baseUrl) : undefined);
	const savedOptions = $derived(
		listServers(inf)
			.filter((s) => !isOpenRouterUrl(s.url))
			.map((s) => ({
				value: s.url,
				label: s.name.trim() ? `${serverLabel(s)} · ${serverLabel({ ...s, name: '' })}` : s.url
			}))
	);
	/** Every model saved on a listed server, for the one-click Use list. */
	const savedModels = $derived(
		listServers(inf)
			.filter((s) => !isOpenRouterUrl(s.url))
			.flatMap((s) =>
				Object.entries(s.models)
					.sort(([a], [b]) => a.localeCompare(b))
					.map(([id, f]) => ({ server: s, id, contextSize: f.contextSize }))
			)
	);

	function useSaved(url: string, id: string) {
		onServerUrlChange(url);
		onModelChange(id);
	}

	/** This form's own URL, when it isn't a saved server. */
	const unsavedUrl = $derived(
		form.baseUrl && !savedServer && !isOpenRouterUrl(form.baseUrl) ? form.baseUrl : ''
	);
	/** The option that shows a field for a URL not saved yet. */
	const OTHER = '__other__';
	let typingUrl = $state(false);

	// What the saved server knows fills the fields the form leaves blank. The
	// form itself stays blank (display only), so the job keeps following the
	// server; a value typed here is moved onto the server on save
	// (`writeBackModelForm`).
	const saved = $derived(remote ? modelFacts(inf, form.baseUrl, form.modelId) : null);
	const keyShown = $derived(
		!remote || form.keyTouched || form.apiKey.trim()
			? form.apiKeyId
			: (form.apiKeyId ?? savedServer?.apiKeyId ?? null)
	);
	const showSavedSize = $derived(
		remote && form.contextSize === '' && !form.contextTouched && saved?.contextSize != null
	);
	const contextShown = $derived(showSavedSize ? (saved?.contextSize ?? '') : form.contextSize);
	const visionAutoLabel = $derived(
		saved?.vision != null ? `Saved: ${saved.vision ? 'yes' : 'no'}` : 'Saved / Settings'
	);

	function savedTitle(f: SavedModelFacts): string {
		const who = f.contextSource === 'manual' ? 'Typed by you' : 'Reported by the server';
		return `${who} on ${new Date(f.updatedAt).toLocaleDateString()}. Settings → Inference → Saved servers.`;
	}

	function onKeySelect(id: string | null) {
		form.apiKeyId = id;
		if (remote) form.keyTouched = true;
	}

	function onContextInput(value: string) {
		const n = parseInt(value, 10);
		form.contextSize = !Number.isNaN(n) && n > 0 ? n : '';
		if (remote) form.contextTouched = true;
	}

	function onVisionChange(value: JobModelForm['vision']) {
		form.vision = value;
		if (remote) form.visionTouched = true;
	}

	// The probed models, the saved server's models and the selected id, so a
	// saved server lists its models before a probe.
	const modelIdOptions = $derived(
		[
			...new Set([
				...probedModels.map((m) => m.id),
				...Object.keys(savedServer?.models ?? {}).sort((a, b) => a.localeCompare(b)),
				...(form.modelId ? [form.modelId] : [])
			])
		].filter(Boolean)
	);

	// Resolved through the same descriptor the runner uses, so the editor can't
	// promise a tuning or an effort level that won't be applied.
	const backendOverride = $derived(
		form.source !== 'settings' && form.baseUrl.trim()
			? {
					baseUrl: form.baseUrl.trim(),
					modelId: form.modelId.trim() || undefined,
					discovered: form.discovered ?? undefined
				}
			: undefined
	);
	const samplingFamily = $derived(resolveBackendDescriptor(backendOverride).samplingFamily);
	const effortCaps = $derived(resolveBackendDescriptor(backendOverride).reasoningEffort);
	// "Inherit" is only meaningful if you can see what it inherits: the model's
	// own choice, else Settings → Inference → Model defaults.
	const inherited = $derived(turnReasoning(resolveBackendDescriptor(backendOverride)));
	const effortOptions = $derived.by(() => {
		const levels = effortCaps?.levels ?? KNOWN_EFFORT_LEVELS;
		return form.effort && !levels.includes(form.effort) ? [...levels, form.effort] : levels;
	});
	const effortApplies = $derived(
		!form.effort || (effortCaps?.levels.includes(form.effort) ?? false)
	);
	const profileExplanation = $derived(
		describeSamplingProfile(samplingFamily, !!form.discovered?.sampling)
	);

	// Warn when the reasoning control can't reach this server: silently
	// offering a switch that does nothing is how that bug once went unnoticed
	// for a whole overnight run.
	const reasoningCapsNote = $derived.by(() => {
		const caps = form.discovered?.reasoning;
		if (caps?.supported && caps.toggle === 'reasoning_effort' && !effortCaps) {
			return "This server reports a reasoning_effort control but doesn't say which levels it accepts, so effort can't be set from here.";
		}
		if (form.reasoning === 'inherit') return null;
		if (caps?.supported && caps.toggle === 'reasoning_effort') {
			if (form.reasoning !== 'off' || effortCaps?.levels.includes('none')) return null;
			return `This model can't stop thinking, so off uses its lowest effort (${effortCaps?.levels[0]}).`;
		}
		// `effort` is OpenRouter's and Claude's, and this app sets it.
		if (caps?.supported && !['chat_template_kwargs', 'effort'].includes(caps.toggle)) {
			return `This server reports its reasoning toggle as "${caps.toggle}", which this app can't set. The choice above will not reach the model — configure it server-side.`;
		}
		if (caps && !caps.supported) {
			return 'The last probe reported that this model has no reasoning mode to toggle.';
		}
		return null;
	});

	function onServerUrlChange(url: string) {
		typingUrl = false;
		if (url === form.baseUrl) return;
		form.baseUrl = url;
		// What belonged to the old server doesn't carry over.
		form.apiKeyId = null;
		form.apiKey = '';
		form.contextSize = '';
		form.vision = 'auto';
		form.keyTouched = false;
		form.contextTouched = false;
		form.visionTouched = false;
		probedModels = [];
		probeError = null;
		probeNote = null;
		// A saved server's model list is known before a probe: keep the model
		// when the server has it, else take the one used there last.
		const server = findServer(inf, url);
		if (server && !(form.modelId in server.models)) {
			form.modelId = lastUsedModel(server) ?? form.modelId;
			form.discovered = null;
		}
	}

	/**
	 * Pick a model. Its context and vision come from the saved server, which
	 * learns what the last probe reported about it; a value typed by hand there
	 * is kept. A size typed for the old model doesn't carry over.
	 */
	function onModelChange(id: string, how: 'auto-probe' | 'pressed-probe' = 'auto-probe') {
		if (id !== form.modelId) {
			form.modelId = id;
			form.contextSize = '';
			form.vision = 'auto';
			form.contextTouched = false;
			form.visionTouched = false;
		}
		const picked = probedModels.find((x) => x.id === id);
		const caps = probedModelCaps(picked);
		if (picked) {
			const contextSize = caps.contextSize ?? probedDefaultContext;
			recordFacts(
				form.baseUrl,
				id,
				{ contextSize, vision: caps.vision, reasoningCaps: caps.reasoningCaps },
				how
			);
		}
		// Caps are per model: re-picking replaces them.
		form.discovered = picked
			? {
					reasoning: picked.reasoning ?? null,
					sampling: picked.sampling ?? null,
					parallel: picked.parallel ?? null
				}
			: null;
		if (!form.sourceTouched) form.samplingSource = defaultSourceForCaps(form.discovered);
	}

	async function probeModel() {
		if (!form.baseUrl.trim()) {
			probeError = 'Pick or enter a server URL first.';
			return;
		}
		probing = true;
		probeError = null;
		probeNote = null;
		try {
			const result = await probeInferenceServer(form.baseUrl.trim(), keyShown, form.apiKey.trim());
			// The probe's spelling of the same URL: not a server change.
			form.baseUrl = result.base_url;
			probedModels = result.models;
			recordListedModels(
				result.base_url,
				result.models.map((m) => ({ id: m.id, facts: probedModelCaps(m) }))
			);
			probedDefaultContext =
				typeof result.default_context_size === 'number' && result.default_context_size > 0
					? result.default_context_size
					: null;
			// A pressed Probe replaces a size typed by hand, as in Settings.
			const pick = pickProbedModel(result.models, form.modelId);
			if (pick) onModelChange(pick.id, 'pressed-probe');
			const size =
				typeof form.contextSize === 'number'
					? form.contextSize
					: modelFacts(getSettings().inferenceBackend, form.baseUrl, form.modelId)?.contextSize;
			const n = result.models.length;
			probeNote =
				`Found ${n} model${n === 1 ? '' : 's'}` +
				(typeof size === 'number'
					? `, ${size.toLocaleString()}-token context.`
					: '. No context size reported — enter it manually.');
		} catch (e) {
			probeError = errMessage(e);
		} finally {
			probing = false;
		}
	}

	function setSource(next: ModelSource) {
		if (next === form.source) return;
		if (next === 'openrouter') {
			form.baseUrl = OPENROUTER_BASE_URL;
			orCatalog = getOpenRouterCatalog();
			orError = null;
			probedModels = [];
			probeError = null;
			probeNote = null;
		} else if (form.source === 'openrouter') {
			if (form.baseUrl === OPENROUTER_BASE_URL) form.baseUrl = '';
			orCatalog = null;
			orError = null;
		}
		form.source = next;
		// Start a blank remote form on the server Settings → Inference uses.
		if (next === 'remote' && !form.baseUrl.trim() && inf.mode === 'remote') {
			const active = findServer(inf, inf.remoteBaseUrl);
			if (active && !active.hidden) {
				form.modelId = inf.remoteModelId;
				onServerUrlChange(active.url);
			}
		}
	}

	async function loadOpenRouterModels() {
		orLoading = true;
		orError = null;
		try {
			const models = await refreshOpenRouterCatalog();
			orCatalog = models;
			const pick = pickOpenRouterModel(models, form.modelId);
			// A still-valid selection keeps the user's manual context/vision edits.
			if (pick !== form.modelId) onOpenRouterModelSelect(pick);
		} catch (e) {
			orError = errMessage(e);
		} finally {
			orLoading = false;
		}
	}

	function onOpenRouterModelSelect(id: string) {
		form.modelId = id;
		const m = orCatalog?.find((x) => x.id === id);
		if (!m) return;
		const caps = openRouterModelCaps(m);
		if (caps.contextSize !== null) form.contextSize = caps.contextSize;
		form.vision = caps.vision ? 'yes' : 'no';
	}
</script>

<ModeSelector
	{name}
	value={none ? 'none' : form.source}
	onchange={choose}
	options={sourceOptions}
/>
{#if form.source !== 'settings' && !none}
	<div class="model-fields">
		{#if form.source === 'openrouter'}
			<div class="model-row">
				<label class="model-field grow">
					<span class="sublabel">API key</span>
					<ApiKeyPicker selectedId={form.apiKeyId} onSelect={(id) => (form.apiKeyId = id)} />
				</label>
				<button
					type="button"
					class="btn probe-btn"
					disabled={orLoading}
					title="Fetch the OpenRouter model catalog."
					onclick={loadOpenRouterModels}
				>
					{orLoading ? 'Loading…' : 'Load models'}
				</button>
			</div>
			{#if orCatalog}
				<div class="model-row">
					<!-- A div, not a label: a label forwards every click inside it to the
					     picker's trigger button, which re-opened the list after a pick. -->
					<div class="model-field grow">
						<span class="sublabel">Model</span>
						<OpenRouterModelPicker
							models={orCatalog}
							selectedId={form.modelId}
							onSelect={onOpenRouterModelSelect}
							toolsOnly={false}
						/>
					</div>
				</div>
			{/if}
			{#if orError}
				<span class="probe-status error-text">{orError}</span>
			{/if}
		{:else}
			{#if savedModels.length > 0}
				<div class="saved-list" role="list" aria-label="Saved servers">
					<span class="sublabel">Saved servers</span>
					{#each savedModels as m (m.server.url + m.id)}
						{@const current = savedServer?.url === m.server.url && form.modelId === m.id}
						<div class="saved-row" role="listitem">
							<span class="saved-model" title={m.id}>{m.id}</span>
							<span class="saved-detail">
								{serverLabel(m.server)}{m.contextSize ? ` · ${m.contextSize}` : ''}
							</span>
							{#if current}
								<span class="saved-tag">In use</span>
							{:else}
								<button
									type="button"
									class="btn btn-small"
									aria-label="Use {m.id} on {serverLabel(m.server)}"
									onclick={() => useSaved(m.server.url, m.id)}
								>
									Use
								</button>
							{/if}
						</div>
					{/each}
				</div>
			{/if}
			<div class="model-row">
				<label class="model-field grow">
					<span class="sublabel">Server URL</span>
					<select
						value={typingUrl ? OTHER : (savedServer?.url ?? form.baseUrl)}
						onchange={(e) => {
							const v = e.currentTarget.value;
							if (v === OTHER) typingUrl = true;
							else onServerUrlChange(v);
						}}
					>
						<option value="" disabled>Select a server…</option>
						{#if savedOptions.length > 0}
							<optgroup label="Saved servers">
								{#each savedOptions as o (o.value)}
									<option value={o.value}>{o.label}</option>
								{/each}
							</optgroup>
						{/if}
						{#if unsavedUrl}
							<option value={unsavedUrl}>{unsavedUrl}</option>
						{/if}
						<option value={OTHER}>Another server…</option>
					</select>
				</label>
				<button
					type="button"
					class="btn probe-btn"
					disabled={probing || !form.baseUrl}
					title="Connect to the selected server to list its models and detect context size + vision."
					onclick={probeModel}
				>
					{probing ? 'Probing…' : 'Probe'}
				</button>
			</div>
			{#if typingUrl}
				<div class="model-row">
					<label class="model-field grow">
						<span class="sublabel">New server URL</span>
						<!-- svelte-ignore a11y_autofocus -->
						<input
							type="text"
							placeholder="http://localhost:8080"
							autofocus
							onchange={(e) => onServerUrlChange(e.currentTarget.value.trim())}
						/>
					</label>
				</div>
			{/if}
			<div class="model-row">
				<label class="model-field grow">
					<span class="sublabel">Model</span>
					<select
						value={form.modelId}
						disabled={modelIdOptions.length === 0}
						onchange={(e) => onModelChange(e.currentTarget.value)}
					>
						{#if modelIdOptions.length === 0}
							<option value="" disabled selected>Probe the server to list models</option>
						{:else}
							{#each modelIdOptions as id (id)}
								<option value={id}>{id}</option>
							{/each}
						{/if}
					</select>
				</label>
				<label class="model-field grow">
					<span class="sublabel">API key <span class="optional">(optional)</span></span>
					<ApiKeyPicker selectedId={keyShown} onSelect={onKeySelect} />
				</label>
			</div>
			{#if probeError}
				<span class="probe-status error-text">Probe failed: {probeError}</span>
			{:else if probeNote}
				<span class="probe-status">{probeNote}</span>
			{/if}
		{/if}

		<div class="model-row">
			<label
				class="model-field grow"
				title="Context window of the remote model, in tokens. Used for prompt-budget and compaction math. Blank uses the size saved for this server and model, then the Settings size. Probe auto-fills this."
			>
				<span class="sublabel">
					Context size (tokens)
					{#if showSavedSize && saved}
						<span class="saved-tag" title={savedTitle(saved)}>Saved</span>
					{/if}
				</span>
				<input
					type="number"
					min="1"
					step="1024"
					value={contextShown}
					oninput={(e) => onContextInput(e.currentTarget.value)}
					placeholder="e.g. 131072 — blank = saved size, then Settings"
				/>
			</label>
			<label
				class="model-field"
				title="Whether this model accepts image input. 'Saved / Settings' uses what Settings → Inference saved for this server and model, then the Settings model's; override it if the probe can't tell."
			>
				<span class="sublabel">Vision</span>
				<select
					value={form.vision}
					onchange={(e) => onVisionChange(e.currentTarget.value as JobModelForm['vision'])}
				>
					<option value="auto">{visionAutoLabel}</option>
					<option value="yes">Supported</option>
					<option value="no">Not supported</option>
				</select>
			</label>
		</div>
	</div>
{/if}

<!-- Outside the override-only fields on purpose: a job running on the
     Settings backend still wants its own reasoning choice. -->
{#if showAdvanced}
	<div class="advanced">
		<Disclosure label="Advanced model behavior">
			<label class="model-field">
				<span class="sublabel">Reasoning</span>
				<select bind:value={form.reasoning}>
					<option value="inherit">Inherit (currently {inherited.thinking ? 'on' : 'off'})</option>
					<option value="on">Always on</option>
					<option value="off">Always off</option>
				</select>
				<span class="adv-hint">
					Reasoning models can spend most of a run thinking. Forcing it off here affects this job
					only.
				</span>
			</label>

			<label class="model-field">
				<span class="sublabel">Reasoning effort</span>
				<select
					value={form.effort ?? ''}
					onchange={(e) => (form.effort = e.currentTarget.value || null)}
					disabled={form.reasoning === 'off'}
				>
					<option value="">
						Inherit (currently {inherited.effort ?? effortCaps?.modelDefault ?? 'model default'})
					</option>
					{#each effortOptions as level (level)}
						<option value={level}>{level}</option>
					{/each}
				</select>
				<span class="adv-hint">
					How hard the model thinks when reasoning is on. Lower levels tell it up front to keep the
					chain short, rather than cutting it off part-way.
					{#if !effortCaps}
						This job's model publishes no effort levels, so the choice is stored but not sent to it.
					{:else if !effortApplies}
						This job's model accepts only {effortCaps.levels.join(', ')}, so it will use its own
						default until you pick one of those.
					{/if}
				</span>
			</label>

			{#if reasoningCapsNote}
				<p class="adv-note">{reasoningCapsNote}</p>
			{/if}

			<label class="model-field">
				<span class="sublabel">Sampling parameters</span>
				<select
					value={form.samplingSource}
					onchange={(e) => {
						form.samplingSource = e.currentTarget.value as SamplingSource;
						form.sourceTouched = true;
					}}
				>
					<option value="server">Server defaults — send nothing</option>
					<option value="profile">App-tuned profile</option>
					<option value="custom">Custom</option>
				</select>
				<span class="adv-hint">
					{#if form.samplingSource === 'server'}
						No sampling fields are sent, so whatever the server is configured with stands.
					{:else if form.samplingSource === 'profile'}
						{profileExplanation}
					{:else}
						Exactly the values below. Leave a field blank to omit it.
					{/if}
				</span>
			</label>

			{#if form.samplingSource === 'custom'}
				<div class="model-row wrap">
					<label class="model-field">
						<span class="sublabel">Temperature</span>
						<input type="number" step="0.05" min="0" bind:value={form.temperature} />
					</label>
					<label class="model-field">
						<span class="sublabel">top_p</span>
						<input type="number" step="0.05" min="0" max="1" bind:value={form.topP} />
					</label>
					<label class="model-field">
						<span class="sublabel">top_k</span>
						<input type="number" step="1" min="0" bind:value={form.topK} />
					</label>
					<label class="model-field">
						<span class="sublabel">min_p</span>
						<input type="number" step="0.01" min="0" max="1" bind:value={form.minP} />
					</label>
					<label class="model-field">
						<span class="sublabel">presence_penalty</span>
						<input type="number" step="0.1" bind:value={form.presencePenalty} />
					</label>
				</div>
				{#if form.source === 'openrouter'}
					<p class="adv-note">
						OpenRouter ignores top_k and min_p — they are dropped from the request rather than
						risking a 400 from a stricter upstream provider.
					</p>
				{/if}
			{/if}
		</Disclosure>
	</div>
{/if}

<style>
	.optional {
		font-weight: normal;
		opacity: 0.7;
	}

	.saved-list {
		display: flex;
		flex-direction: column;
		gap: 4px;
		margin-bottom: 10px;
		max-height: 12em;
		overflow-y: auto;
	}

	.saved-row {
		display: flex;
		align-items: center;
		gap: 8px;
		min-height: 28px;
	}

	.saved-model {
		flex: 1;
		min-width: 0;
		font-size: 0.82rem;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.saved-detail {
		font-size: 0.76rem;
		color: var(--text-secondary);
		white-space: nowrap;
	}

	.saved-tag {
		margin-left: 4px;
		padding: 0 5px;
		font-size: 0.66rem;
		font-weight: 500;
		text-transform: uppercase;
		letter-spacing: 0.03em;
		color: var(--text-secondary);
		border: 1px solid var(--border);
		border-radius: 4px;
	}

	.model-fields {
		display: flex;
		flex-direction: column;
		gap: 8px;
		margin-top: 8px;
	}

	.model-row {
		display: flex;
		gap: 8px;
		align-items: flex-end;
	}

	.model-field {
		display: flex;
		flex-direction: column;
		gap: 4px;
	}

	.model-field.grow {
		flex: 1;
		min-width: 0;
	}

	.model-row.wrap {
		flex-wrap: wrap;
	}

	.model-row.wrap .model-field {
		flex: 1 1 120px;
		min-width: 0;
	}

	.advanced {
		margin-top: 10px;
	}

	.adv-hint {
		font-size: 0.72rem;
		color: var(--text-secondary);
		font-style: italic;
	}

	.adv-note {
		margin: 0;
		padding: 6px 8px;
		border: 1px solid color-mix(in srgb, var(--warning) 40%, var(--border));
		background: color-mix(in srgb, var(--warning) 12%, transparent);
		border-radius: 4px;
		font-size: 0.74rem;
		line-height: 1.35;
	}

	.sublabel {
		font-size: 0.72rem;
		color: var(--text-secondary);
	}

	.probe-btn {
		flex-shrink: 0;
		white-space: nowrap;
	}

	.probe-status {
		font-size: 0.74rem;
		color: var(--text-secondary);
	}
</style>
