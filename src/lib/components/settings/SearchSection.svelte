<script lang="ts">
	import {
		getSettings,
		updateSettings,
		hasBraveApiKey,
		DEFAULT_SEARXNG_URL,
		type AppSettings,
		type SearchProvider
	} from '#lib/stores/settings.ts';
	import { invoke } from '@tauri-apps/api/core';
	import { onMount } from 'svelte';
	import { listen } from '@tauri-apps/api/event';
	import type { DetectedBrowser } from '#lib/ipc/gen/DetectedBrowser.ts';
	import type { BrowserDetectionFailure } from '#lib/ipc/gen/BrowserDetectionFailure.ts';
	import type { BrowserFallbackState } from '#lib/ipc/gen/BrowserFallbackState.ts';
	import { removeBraveApiKey, saveBraveApiKey } from '#lib/stores/searchSecrets.ts';
	import {
		savedSecretPlaceholder,
		secretStoreHint,
		secretStoreKind,
		type SecretStoreKind
	} from '#lib/stores/secrets.ts';
	import { errMessage } from '#lib/utils/error.ts';
	import { callRpc, isTauriRuntime } from '#lib/ipc/transport.ts';

	/** The desktop window; a browser can't reach the secret store or this computer's browsers. */
	const desktop = isTauriRuntime();

	let searchProvider = $state<SearchProvider>(getSettings().searchProvider);
	let searchRecency = $state(getSettings().searchRecency);
	/** A key being typed. Stored when the field loses focus, then cleared. */
	let braveDraft = $state('');
	let braveSaved = $state(hasBraveApiKey());
	let braveError = $state('');
	let storeKind = $state<SecretStoreKind>('keychain');
	if (desktop) void secretStoreKind().then((k) => (storeKind = k));
	let searxngUrl = $state(getSettings().searxngUrl);

	let browserPath = $state(getSettings().browserPath);
	// Detection result for the browser-assisted provider. null = not probed yet.
	let browser = $state<DetectedBrowser | null>(null);
	let browserFailure = $state<BrowserDetectionFailure | null>(null);
	let probing = $state(false);
	// Set while browser mode is degraded and the plain rotation is standing in.
	// Rust owns this state; the card mirrors it and clears when Rust says so.
	let fallback = $state<BrowserFallbackState | null>(null);

	/** In a browser page: what the computer Haruspex runs on found. undefined = not known. */
	let hostBrowser = $state<string | null | undefined>();

	async function askHostBrowser() {
		probing = true;
		try {
			hostBrowser = await callRpc<string | null>('search_browser_version');
		} catch {
			hostBrowser = undefined;
		} finally {
			probing = false;
		}
	}

	/** "Chromium 156" of "Chromium 156.0.8078.159 built on Debian". */
	const shortVersion = (version: string) => version.match(/^.*?\d+(?=\.)/)?.[0] ?? version;

	async function probeBrowser() {
		probing = true;
		try {
			browser = await invoke<DetectedBrowser>('detect_browser', {
				overridePath: browserPath || null
			});
			browserFailure = null;
		} catch (e) {
			browser = null;
			browserFailure = e as BrowserDetectionFailure;
		} finally {
			probing = false;
		}
	}

	onMount(() => {
		// Probe only when the mode is actually selected: launching --version on
		// every Settings visit is process churn for a label most users never
		// read.
		if (!desktop) {
			if (searchProvider === 'browser') void askHostBrowser();
			return;
		}
		if (searchProvider === 'browser') void probeBrowser();
		const unlisten = [
			listen<BrowserFallbackState>('browser-search-fallback', (e) => (fallback = e.payload)),
			listen('browser-search-fallback-cleared', () => (fallback = null))
		];
		return () => void Promise.all(unlisten).then((fns) => fns.forEach((f) => f()));
	});

	function saveBrowserPath() {
		updateSettings({ browserPath });
		void probeBrowser();
	}

	function setSearchProvider(provider: SearchProvider) {
		searchProvider = provider;
		updateSettings({ searchProvider: provider });
		if (provider !== 'browser') return;
		if (!desktop) void askHostBrowser();
		else if (!browser && !browserFailure) void probeBrowser();
	}

	async function saveBraveKey() {
		const value = braveDraft.trim();
		if (!value) return;
		braveError = '';
		try {
			await saveBraveApiKey(value);
			braveDraft = '';
			braveSaved = true;
		} catch (e) {
			braveError = `Could not save the key: ${errMessage(e)}`;
		}
	}

	async function removeBraveKey() {
		await removeBraveApiKey();
		braveSaved = false;
	}

	function saveSearxngUrl() {
		updateSettings({ searxngUrl });
	}

	function setSearchRecency(value: string) {
		searchRecency = value as AppSettings['searchRecency'];
		updateSettings({ searchRecency });
	}
</script>

<section class="settings-section">
	<h2>Web Search</h2>
	<div class="search-provider">
		<label for="search-provider">Search provider:</label>
		<select
			id="search-provider"
			value={searchProvider}
			onchange={(e) => setSearchProvider((e.target as HTMLSelectElement).value as SearchProvider)}
		>
			<option value="auto">Auto (rotates free engines)</option>
			<option value="duckduckgo">DuckDuckGo (no key needed)</option>
			<option value="brave">Brave Search (API key required)</option>
			<option value="searxng">SearXNG (self-hosted)</option>
			<option value="browser">Browser-assisted (requires Chrome or Chromium)</option>
		</select>
	</div>

	{#if searchProvider === 'auto' && !braveSaved}
		<div class="provider-nudge">
			Free public search engines are unreliable — they get rate-limited and their HTML changes break
			scrapers. For stable results, configure
			<strong>Brave Search</strong> (free key, 2,000 queries/month at
			<a href="https://brave.com/search/api/" target="_blank" rel="noopener">
				brave.com/search/api
			</a>) or a self-hosted <strong>SearXNG</strong> instance. Deep research with Auto will use slower
			pacing to compensate.
		</div>
	{/if}

	{#if searchProvider === 'brave' && !desktop}
		<p class="hint">
			{braveSaved ? 'A key is saved.' : 'No key is saved.'} Change it on the computer Haruspex runs on.
		</p>
	{:else if searchProvider === 'brave'}
		<div class="search-field">
			<label for="brave-key">Brave API Key:</label>
			<input
				id="brave-key"
				type="password"
				bind:value={braveDraft}
				onblur={saveBraveKey}
				placeholder={braveSaved ? savedSecretPlaceholder(storeKind) : 'BSA...'}
				title={braveSaved ? secretStoreHint(storeKind) : undefined}
			/>
			{#if braveSaved}
				<button type="button" onclick={removeBraveKey}>Remove key</button>
			{/if}
			{#if braveError}<p class="hint">{braveError}</p>{/if}
			<p class="hint">Get a free key at brave.com/search/api (2,000 queries/month)</p>
		</div>
	{/if}

	{#if searchProvider === 'browser' && !desktop}
		{#if probing}
			<p class="hint">Looking for a browser…</p>
		{:else if hostBrowser}
			<p class="hint" title={hostBrowser}>
				Searches run in {shortVersion(hostBrowser)} on the computer Haruspex runs on.
			</p>
		{:else if hostBrowser === null}
			<p class="hint" title="Until then, searches use the standard rotation.">
				No browser found. Install Chrome or Chromium on the computer Haruspex runs on.
			</p>
		{:else}
			<p class="hint">Searches run in a browser on the computer Haruspex runs on.</p>
		{/if}
	{:else if searchProvider === 'browser'}
		<div class="browser-block">
			{#if fallback}
				<!-- Deliberately not dismissible: dismissing would restore exactly
				     the silence this exists to prevent. It clears when Rust says
				     browser mode worked again. -->
				<div class="warn-card">
					<strong>Browser search is not working.</strong>
					Searches are using the standard rotation instead.
					<div class="warn-reason">{fallback.reason}</div>
					{#if fallback.searched.length}
						<div class="warn-paths">Looked in: {fallback.searched.join(', ')}</div>
					{/if}
				</div>
			{/if}

			{#if probing}
				<p class="hint">Looking for a browser…</p>
			{:else if browser}
				<p class="hint">
					Using <strong>{browser.version}</strong> — <code>{browser.path}</code>
					{#if browser.from_override}(set manually below){/if}
				</p>
				{#if browser.override_error}
					<p class="override-warn" title={browser.override_error}>
						The browser path below didn't work, so Haruspex is using this one.
					</p>
				{/if}
			{:else if browserFailure}
				<div class="warn-card">
					<strong>No Chrome or Chromium found.</strong>
					{#if browserFailure.override_error}
						<div class="warn-reason">{browserFailure.override_error}</div>
					{/if}
					{#if browserFailure.searched.length}
						<div class="warn-paths">Looked in: {browserFailure.searched.join(', ')}</div>
					{/if}
					<div class="warn-reason">
						Any Chromium-based browser works — Chrome, Chromium, Brave or Edge. On Windows, Edge is
						installed by default, so this usually means it lives somewhere unusual; set the path
						below.
					</div>
				</div>
			{/if}

			<button class="btn btn-small" onclick={probeBrowser} disabled={probing}>
				{probing ? 'Checking…' : 'Check again'}
			</button>

			<div class="search-field" style="margin-top: 10px">
				<label for="browser-path">Browser path (optional):</label>
				<input
					id="browser-path"
					type="text"
					bind:value={browserPath}
					onblur={saveBrowserPath}
					placeholder="Detected automatically — set only if detection misses"
				/>
			</div>

			<p class="hint">
				Every search runs in a real browser, which is what gets past the JavaScript checks some
				engines now use — it unlocks Startpage, which the standard rotation can't reach. The browser
				starts when you search and shuts down when idle, and searches take roughly twice as long. If
				no browser is available, searches fall back to the standard rotation and say so.
			</p>
		</div>
	{/if}

	{#if searchProvider === 'searxng'}
		<div class="search-field">
			<label for="searxng-url">SearXNG Instance URL:</label>
			<input
				id="searxng-url"
				type="text"
				bind:value={searxngUrl}
				onblur={saveSearxngUrl}
				placeholder={DEFAULT_SEARXNG_URL}
			/>
		</div>
	{/if}

	<div class="search-provider" style="margin-top: 12px">
		<label for="search-recency">Result recency:</label>
		<select
			id="search-recency"
			value={searchRecency}
			onchange={(e) => setSearchRecency((e.target as HTMLSelectElement).value)}
		>
			<option value="any">Any time</option>
			<option value="day">Past 24 hours</option>
			<option value="week">Past week</option>
			<option value="month">Past month</option>
			<option value="year">Past year</option>
		</select>
	</div>
</section>

<style>
	.browser-block {
		margin-top: 10px;
	}

	.warn-card {
		border: 1px solid var(--warning, #b4791f);
		border-radius: 6px;
		padding: 10px 12px;
		margin-bottom: 10px;
		background: var(--bg-secondary);
		font-size: 0.85rem;
	}

	.warn-reason,
	.warn-paths {
		margin-top: 6px;
		color: var(--text-secondary);
		font-size: 0.8rem;
		word-break: break-word;
	}

	.hint {
		margin: 0 0 16px 0;
	}

	.override-warn {
		margin: -10px 0 16px 0;
		color: var(--warning, #b4791f);
		font-size: 0.85rem;
	}

	.provider-nudge {
		margin: 12px 0;
		padding: 10px 12px;
		font-size: 0.82rem;
		line-height: 1.45;
		color: var(--text-primary);
		background: var(--bg-secondary);
		border-left: 3px solid var(--accent);
		border-radius: 4px;
	}

	.provider-nudge a {
		color: var(--accent);
		text-decoration: underline;
	}

	.search-provider {
		margin-bottom: 12px;
	}

	.search-provider label,
	.search-field label {
		display: block;
		font-size: 0.85rem;
		font-weight: 500;
		margin-bottom: 6px;
	}

	.search-provider select,
	.search-field input,
	.search-provider select option {
		background-color: var(--bg-primary);
		color: var(--text-primary);
	}

	.search-field {
		margin-bottom: 12px;
	}

	/* Not a flex wrapper: that would shrink-wrap the segmented control to
	   its content width instead of letting it fill the pane. */
</style>
