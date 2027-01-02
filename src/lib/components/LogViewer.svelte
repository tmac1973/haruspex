<script lang="ts">
	import { rpc } from '#lib/ipc/rpc.ts';
	import { errMessage } from '#lib/utils/error.ts';
	import { onMount } from 'svelte';
	import { dismissable } from '#lib/actions/dismissable.ts';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import { clearDebugLogs, debugLogChats, getDebugLogs, type DebugLogChat } from '#lib/debugLog.ts';
	import { redactForReport } from '#lib/reportRedact.ts';
	import { createCopyAction, createKeyedCopyAction } from '#lib/utils/clipboard.svelte.ts';
	import { getSettings } from '#lib/stores/settings.ts';
	import { firstImageEntry } from '#lib/image/entries.ts';
	import type { CombinedSearchStats } from '#lib/ipc/gen/CombinedSearchStats.ts';
	import type { EngineLifetimeStats } from '#lib/ipc/gen/EngineLifetimeStats.ts';
	import type { EngineSessionStats } from '#lib/ipc/gen/EngineSessionStats.ts';
	import type { GlobalCounters } from '#lib/ipc/gen/GlobalCounters.ts';
	import type { SearchFailureKind } from '#lib/ipc/gen/SearchFailureKind.ts';

	type LogTab =
		| 'app'
		| 'llm'
		| 'tts'
		| 'speech'
		| 'whisperVideo'
		| 'image'
		| 'mcp'
		| 'crashes'
		| 'debug'
		| 'tools'
		| 'stats';
	/**
	 * The Image tab's two sources: the bundled engine's own output, and the
	 * calls Haruspex makes to a ComfyUI server (comfy.rs).
	 */
	type ImageLogSource = 'engine' | 'comfyui';

	interface Props {
		open: boolean;
		onclose: () => void;
	}

	// Stats payload shape returned by the Rust `get_search_stats` command —
	// ts-rs-generated from the Rust structs.
	type FailureKey = SearchFailureKind;
	const FAILURE_KEYS: FailureKey[] = [
		'http',
		'rate_limited',
		'parse',
		'empty',
		'irrelevant',
		'network',
		'timeout',
		'other'
	];
	const FAILURE_LABELS: Record<FailureKey, string> = {
		http: 'HTTP',
		rate_limited: 'RateLim',
		parse: 'Parse',
		empty: 'Empty',
		irrelevant: 'Decoy',
		network: 'Net',
		timeout: 'Timeout',
		other: 'Other'
	};

	type CombinedStats = CombinedSearchStats;

	interface UnifiedRow {
		engine: string;
		attempts: number;
		successes: number;
		failures: Record<FailureKey, number>;
		total_latency_ms: number;
		max_latency_ms: number;
		total_failure_latency_ms: number;
		last_success_at: number | null;
		last_failure_at: number | null;
		first_choice_attempts: number;
		fallback_attempts: number;
		fallback_successes: number;
	}

	let { open, onclose }: Props = $props();
	let activeTab = $state<LogTab>('app');
	// Opens on the backend Settings → Image generation has chosen.
	let imageSource = $state<ImageLogSource>(
		firstImageEntry()?.backend === 'comfyui' ? 'comfyui' : 'engine'
	);
	let logLines = $state<string[]>([]);
	let statsData = $state<CombinedStats | null>(null);
	/** Why the open tab couldn't be read. */
	let fetchError = $state<string | null>(null);
	let logContainer: HTMLDivElement | undefined = $state();
	let pollInterval: ReturnType<typeof setInterval> | null = null;
	let wasAtBottom = true;
	let humanReadable = $state(false);
	let filterText = $state('');
	let turnFilter = $state('');
	let categoryFilter = $state('');
	/** A chat's id: shows only the lines from that chat's turns. */
	let chatFilter = $state('');
	let logChats = $state<DebugLogChat[]>([]);
	let filterInput: HTMLInputElement | undefined = $state();

	const STRUCTURED_TABS: ReadonlySet<LogTab> = new Set(['debug', 'tools']);
	const PREFIX_RE = /^\[([^\]]+)\](?:\s+\[turn (\d+)\])?\s+\[([^\]]+)\]\s+/;

	const filtersActive = $derived(
		filterText.trim() !== '' || turnFilter !== '' || categoryFilter !== '' || chatFilter !== ''
	);

	/** The chosen chat's turn ids, or null when no chat is chosen. */
	const chatTurns = $derived.by(() => {
		if (!chatFilter) return null;
		return new Set(logChats.find((c) => c.id === chatFilter)?.turns ?? []);
	});

	/**
	 * Turn / category facets, read straight off the line prefix.
	 *
	 * Deliberately uses PREFIX_RE alone rather than `parseLine` — the latter
	 * brute-forces `JSON.parse` at every `{` in the line looking for the data
	 * payload, which is far too costly to run across a full 5000-entry buffer
	 * on every 2s poll. The prefix regex gives us everything the facets need.
	 */
	/** Collect the distinct values of one PREFIX_RE capture group. */
	function distinctPrefixField(group: 2 | 3): string[] {
		const seen: Record<string, true> = {};
		for (const l of logLines) {
			const m = l.match(PREFIX_RE);
			const v = m?.[group];
			if (v) seen[v] = true;
		}
		return Object.keys(seen);
	}

	const availableTurns = $derived(
		distinctPrefixField(2)
			.filter((t) => !chatTurns || chatTurns.has(t))
			.sort((a, b) => Number(a) - Number(b))
	);
	const availableCategories = $derived(distinctPrefixField(3).sort());

	const filteredLines = $derived.by(() => {
		const base =
			activeTab === 'mcp' && mcpAppOnly
				? logLines.filter((l) => l.startsWith(MCP_APP_PREFIX))
				: logLines;
		if (!filtersActive) return base;
		const needle = filterText.trim().toLowerCase();
		return base.filter((l) => {
			if (turnFilter || categoryFilter || chatTurns) {
				const m = l.match(PREFIX_RE);
				if (chatTurns && !(m?.[2] && chatTurns.has(m[2]))) return false;
				if (turnFilter && m?.[2] !== turnFilter) return false;
				if (categoryFilter && m?.[3] !== categoryFilter) return false;
			}
			return !needle || l.toLowerCase().includes(needle);
		});
	});

	function clearFilters() {
		filterText = '';
		turnFilter = '';
		categoryFilter = '';
		chatFilter = '';
	}

	/** A Pretty entry as it reads on screen: its header line, message and data. */
	function entryText(p: ParsedLine): string {
		const head = [p.timestamp, p.turn ? `turn ${p.turn}` : '', p.category, p.message]
			.filter(Boolean)
			.join(' ');
		return p.pretty ? `${head}\n${p.pretty}` : head;
	}

	function handleKeydown(e: KeyboardEvent) {
		if ((e.ctrlKey || e.metaKey) && e.key === 'f') {
			e.preventDefault();
			filterInput?.focus();
			filterInput?.select();
		}
	}

	interface ParsedLine {
		timestamp?: string;
		turn?: string;
		category?: string;
		message?: string;
		pretty?: string;
	}

	function parseLine(raw: string): ParsedLine {
		const m = raw.match(PREFIX_RE);
		if (!m) return {};
		const rest = raw.slice(m[0].length);
		// The structured logger appends JSON-serialized data after the
		// message text. Walk forward to the first { or [ that successfully
		// parses to the end of the line — message text may itself contain
		// stray brackets, so the first one isn't always the right anchor.
		for (let i = 0; i < rest.length; i++) {
			const ch = rest[i];
			if (ch !== '{' && ch !== '[') continue;
			try {
				const parsed = JSON.parse(rest.slice(i));
				return {
					timestamp: m[1],
					turn: m[2],
					category: m[3],
					message: rest.slice(0, i).trimEnd(),
					pretty: JSON.stringify(parsed, null, 2)
				};
			} catch {
				// keep scanning
			}
		}
		return { timestamp: m[1], turn: m[2], category: m[3], message: rest };
	}

	function formatTimestamp(iso: string): string {
		// `2026-05-13T12:34:56.789Z` → `12:34:56.789`
		const t = iso.indexOf('T');
		const z = iso.lastIndexOf('Z');
		if (t < 0) return iso;
		return iso.slice(t + 1, z > t ? z : undefined);
	}

	// MCP servers are many rather than one, so their logs are fetched per
	// selected server rather than from a fixed command like the sidecars.
	const mcpServers = $derived(getSettings().integrations.mcp.servers);
	let mcpServerId = $state<string | null>(null);
	/**
	 * Hide the server's own output and show only what Haruspex did.
	 *
	 * Some servers print a line per request whatever you ask of them — GitHub's
	 * logs "client log level set" on every call — which buries the handful of
	 * lines that answer why something went wrong.
	 */
	let mcpAppOnly = $state(false);
	const MCP_APP_PREFIX = '[haruspex]';
	const selectedMcpServer = $derived(
		mcpServers.find((s) => s.id === mcpServerId) ?? mcpServers[0] ?? null
	);

	type SidecarTab = Exclude<LogTab, 'image' | 'mcp' | 'crashes' | 'debug' | 'tools' | 'stats'>;

	const tabLogs: Record<SidecarTab, () => Promise<string[]>> = {
		app: rpc.get_app_logs,
		llm: rpc.get_server_logs,
		tts: rpc.get_tts_logs,
		speech: rpc.speech_to_text_logs,
		whisperVideo: rpc.whisper_video_logs
	};

	const clearLogs: Record<SidecarTab, () => Promise<void>> = {
		app: rpc.clear_app_logs,
		llm: rpc.clear_server_logs,
		tts: rpc.clear_tts_logs,
		speech: rpc.speech_to_text_clear_logs,
		whisperVideo: rpc.whisper_video_clear_logs
	};

	/**
	 * The tabs as the sidebar groups them: Haruspex's own logs and stats, then
	 * the servers it runs or talks to, then crash reports. A sidebar rather
	 * than a tab strip, so the header's buttons always fit.
	 */
	const TAB_GROUPS: { label: string; tabs: LogTab[] }[] = [
		{ label: 'Haruspex', tabs: ['app', 'debug', 'tools', 'stats'] },
		{ label: 'Servers', tabs: ['llm', 'tts', 'speech', 'whisperVideo', 'image', 'mcp'] },
		{ label: '', tabs: ['crashes'] }
	];

	const tabLabels: Record<LogTab, string> = {
		app: 'App',
		llm: 'LLM',
		tts: 'TTS',
		speech: 'Speech',
		whisperVideo: 'Video whisper',
		image: 'Image',
		mcp: 'MCP',
		crashes: 'Crashes',
		debug: 'Debug',
		tools: 'Tools',
		stats: 'Stats'
	};

	/**
	 * Counts fetches, so a slow one for the tab you just left can't land
	 * after the new tab's and replace its lines.
	 */
	let fetchSeq = 0;

	async function fetchLogs() {
		const seq = ++fetchSeq;
		try {
			if (activeTab === 'stats') {
				const stats = await rpc.get_search_stats();
				if (seq !== fetchSeq) return;
				statsData = stats;
				fetchError = null;
				return;
			}
			let lines: string[];
			if (activeTab === 'crashes') {
				// The crash telemetry is a single multi-line file, not a ring
				// buffer of lines — fetch the whole thing and split for display.
				const text = await rpc.get_llama_crash_log();
				lines = text ? text.replace(/\n$/, '').split('\n') : [];
			} else if (activeTab === 'debug') {
				// Frontend-side ring buffer; no Tauri round-trip needed.
				lines = getDebugLogs();
				logChats = debugLogChats();
			} else if (activeTab === 'mcp') {
				// A server that is stopped, or that never printed anything, is a
				// normal state rather than a failure — say so instead of showing
				// an empty pane.
				lines = selectedMcpServer ? await rpc.mcp_server_logs({ id: selectedMcpServer.id }) : [];
			} else if (activeTab === 'image') {
				lines = await (imageSource === 'engine' ? rpc.image_engine_logs() : rpc.comfy_logs());
			} else if (activeTab === 'tools') {
				// Same buffer, narrowed to tool start/end lines so you can
				// see exactly what arguments the model passed to each tool
				// without scrolling past API and loop chatter.
				lines = getDebugLogs().filter((l) => /\[agent\] tool (start|end):/.test(l));
				logChats = debugLogChats();
			} else {
				lines = await tabLogs[activeTab]();
			}
			if (seq !== fetchSeq) return;
			logLines = lines;
			fetchError = null;
			if (wasAtBottom && logContainer) {
				requestAnimationFrame(() => {
					if (logContainer) {
						logContainer.scrollTop = logContainer.scrollHeight;
					}
				});
			}
		} catch (e) {
			if (seq !== fetchSeq) return;
			fetchError = errMessage(e);
			logLines = [];
		}
	}

	function normalizeSession(e: EngineSessionStats): UnifiedRow {
		const failures: Record<FailureKey, number> = {
			http: e.failures_by_kind.http ?? 0,
			rate_limited: e.failures_by_kind.rate_limited ?? 0,
			parse: e.failures_by_kind.parse ?? 0,
			empty: e.failures_by_kind.empty ?? 0,
			irrelevant: e.failures_by_kind.irrelevant ?? 0,
			network: e.failures_by_kind.network ?? 0,
			timeout: e.failures_by_kind.timeout ?? 0,
			other: e.failures_by_kind.other ?? 0
		};
		return {
			engine: e.engine,
			attempts: e.attempts,
			successes: e.successes,
			failures,
			total_latency_ms: e.total_latency_ms,
			max_latency_ms: e.max_latency_ms,
			total_failure_latency_ms: e.total_failure_latency_ms,
			last_success_at: e.last_success_at,
			last_failure_at: e.last_failure_at,
			first_choice_attempts: e.first_choice_attempts,
			fallback_attempts: e.fallback_attempts,
			fallback_successes: e.fallback_successes
		};
	}

	function normalizeLifetime(e: EngineLifetimeStats): UnifiedRow {
		return {
			engine: e.engine,
			attempts: e.attempts,
			successes: e.successes,
			failures: {
				http: e.fail_http,
				rate_limited: e.fail_rate_limited,
				parse: e.fail_parse,
				empty: e.fail_empty,
				irrelevant: e.fail_irrelevant,
				network: e.fail_network,
				timeout: e.fail_timeout,
				other: e.fail_other
			},
			total_latency_ms: e.total_latency_ms,
			max_latency_ms: e.max_latency_ms,
			total_failure_latency_ms: e.total_failure_latency_ms,
			last_success_at: e.last_success_at,
			last_failure_at: e.last_failure_at,
			first_choice_attempts: e.first_choice_attempts,
			fallback_attempts: e.fallback_attempts,
			fallback_successes: e.fallback_successes
		};
	}

	function pct(num: number, denom: number): string {
		if (denom <= 0) return '—';
		return `${((num / denom) * 100).toFixed(1)}%`;
	}

	function meanMs(row: UnifiedRow): string {
		if (row.successes <= 0) return '—';
		return Math.round(row.total_latency_ms / row.successes).toString();
	}

	function meanFailMs(row: UnifiedRow): string {
		const failures = row.attempts - row.successes;
		if (failures <= 0 || row.total_failure_latency_ms <= 0) return '—';
		return Math.round(row.total_failure_latency_ms / failures).toString();
	}

	function age(ts: number | null): string {
		if (!ts) return 'never';
		const s = Math.max(0, Math.floor((Date.now() - ts) / 1000));
		if (s < 60) return `${s}s ago`;
		if (s < 3600) return `${Math.floor(s / 60)}m ago`;
		if (s < 86400) return `${Math.floor(s / 3600)}h ago`;
		return `${Math.floor(s / 86400)}d ago`;
	}

	/**
	 * The per-day stats as a grid: days newest first, engines busiest first,
	 * and a lookup for each day's engine row and global counter.
	 */
	function dailyGrid(daily: CombinedSearchStats['daily']) {
		const days = [...new Set(daily.engines.map((e) => e.day))];
		for (const g of daily.globals) if (!days.includes(g.day)) days.push(g.day);
		days.sort().reverse();
		const tries: Record<string, number> = {};
		for (const e of daily.engines) tries[e.engine] = (tries[e.engine] ?? 0) + e.attempts;
		const engines = Object.keys(tries).sort((a, b) => tries[b] - tries[a]);
		const cell = (day: string, engine: string) =>
			daily.engines.find((e) => e.day === day && e.engine === engine);
		const global = (day: string, key: string) =>
			daily.globals.find((g) => g.day === day && g.key === key)?.value ?? 0;
		return { days, engines, cell, global };
	}

	/** A cell's colour band: green from 80% working, amber from 50%, red below. */
	function okBand(successes: number, attempts: number): string {
		const rate = successes / attempts;
		return rate >= 0.8 ? 'ok-good' : rate >= 0.5 ? 'ok-warn' : 'ok-bad';
	}

	function lifetimeGlobalsObj(g: CombinedSearchStats['lifetime']['globals']): GlobalCounters {
		return {
			cache_hits: g.cache_hits ?? 0,
			total_queries: g.total_queries ?? 0,
			all_engines_failed: g.all_engines_failed ?? 0,
			browser_fallbacks: g.browser_fallbacks ?? 0
		};
	}

	function startPolling() {
		stopPolling();
		void fetchLogs();
		pollInterval = setInterval(fetchLogs, 2000);
	}

	function stopPolling() {
		if (pollInterval) {
			clearInterval(pollInterval);
			pollInterval = null;
		}
	}

	function handleScroll() {
		if (!logContainer) return;
		wasAtBottom =
			logContainer.scrollHeight - logContainer.scrollTop - logContainer.clientHeight < 30;
	}

	function switchTab(tab: LogTab) {
		activeTab = tab;
		logLines = [];
		wasAtBottom = true;
		// Turn/category ids don't carry across tabs, so a stale facet would
		// silently filter everything out. Free-text search is kept — searching
		// the same string across tabs is a normal thing to want.
		turnFilter = '';
		categoryFilter = '';
		chatFilter = '';
		startPolling();
	}

	const copyLogs = createCopyAction();
	const copyEntry = createKeyedCopyAction();
	let clearState = $state<'idle' | 'cleared'>('idle');
	// Lifetime stats reset awaits ConfirmDialog approval.
	let confirmingStatsReset = $state(false);

	function markCleared() {
		clearState = 'cleared';
		setTimeout(() => {
			clearState = 'idle';
		}, 1200);
	}

	async function resetLifetimeStats() {
		confirmingStatsReset = false;
		try {
			await rpc.reset_lifetime_search_stats();
			await fetchLogs();
		} catch (e) {
			console.error('Failed to reset lifetime search stats:', e);
		}
		markCleared();
	}

	async function clearCurrentLog() {
		if (activeTab === 'stats') {
			confirmingStatsReset = true;
			return;
		}
		try {
			if (activeTab === 'crashes') {
				await rpc.clear_llama_crash_log();
				logLines = [];
			} else if (activeTab === 'debug' || activeTab === 'tools') {
				// Frontend ring buffer — both tabs read from it; clearing once
				// empties them both.
				clearDebugLogs();
				logLines = [];
				logChats = [];
				chatFilter = '';
				turnFilter = '';
			} else if (activeTab === 'image') {
				await (imageSource === 'engine' ? rpc.image_engine_clear_logs() : rpc.comfy_clear_logs());
				logLines = [];
			} else if (activeTab === 'mcp') {
				if (selectedMcpServer) {
					await rpc.mcp_clear_server_logs({ id: selectedMcpServer.id });
				}
				logLines = [];
			} else {
				await clearLogs[activeTab]();
				logLines = [];
			}
		} catch (e) {
			console.error('Failed to clear logs:', e);
		}
		markCleared();
	}

	$effect(() => {
		if (open) {
			startPolling();
		} else {
			stopPolling();
		}
	});

	onMount(() => {
		return () => stopPolling();
	});
</script>

{#if open}
	<!-- While the reset confirmation is up, Esc should cancel only the
	     dialog (its own dismissable handles that), not close the viewer. -->
	<div
		class="backdrop"
		use:dismissable={() => {
			if (!confirmingStatsReset) onclose();
		}}
	>
		<div class="modal" role="dialog" tabindex="-1" onkeydown={handleKeydown}>
			<div class="modal-header">
				<h2 class="title">Logs <span class="title-tab">· {tabLabels[activeTab]}</span></h2>
				<div class="header-actions">
					{#if STRUCTURED_TABS.has(activeTab)}
						<button
							class="toggle-btn"
							class:active={humanReadable}
							onclick={() => (humanReadable = !humanReadable)}
							title="Toggle pretty formatting (raw is best for copy/paste)"
						>
							{humanReadable ? 'Pretty' : 'Raw'}
						</button>
					{/if}
					{#if activeTab === 'mcp'}
						<button
							class="toggle-btn"
							class:active={mcpAppOnly}
							onclick={() => (mcpAppOnly = !mcpAppOnly)}
							title="Show only the lines Haruspex wrote, hiding the server's own output"
						>
							Haruspex only
						</button>
					{/if}
					<button
						class="copy-btn"
						onclick={clearCurrentLog}
						title={activeTab === 'stats'
							? 'Reset lifetime search statistics (session stats are not affected)'
							: 'Clear the in-memory log buffer for this tab'}
					>
						{#if activeTab === 'stats'}
							{clearState === 'cleared' ? 'Reset' : 'Reset lifetime'}
						{:else}
							{clearState === 'cleared' ? 'Cleared' : 'Clear'}
						{/if}
					</button>
					{#if activeTab === 'image'}
						<select
							class="mcp-picker"
							aria-label="Image log"
							value={imageSource}
							onchange={(e) => {
								imageSource = e.currentTarget.value as ImageLogSource;
								logLines = [];
								void fetchLogs();
							}}
						>
							<option value="engine">Bundled engine</option>
							<option value="comfyui">ComfyUI calls</option>
						</select>
					{/if}
					{#if activeTab === 'mcp' && mcpServers.length > 1}
						<select
							class="mcp-picker"
							value={selectedMcpServer?.id ?? ''}
							onchange={(e) => {
								mcpServerId = e.currentTarget.value;
								logLines = [];
								void fetchLogs();
							}}
						>
							{#each mcpServers as server (server.id)}
								<option value={server.id}>{server.label}</option>
							{/each}
						</select>
					{/if}
					{#if activeTab !== 'stats'}
						<button
							class="copy-btn"
							onclick={() =>
								copyLogs.copy(async () => (await redactForReport(filteredLines)).join('\n'))}
							title={filtersActive
								? 'Copy the filtered lines to clipboard'
								: 'Copy current log tab to clipboard for bug reports'}
						>
							{copyLogs.state === 'copied'
								? 'Copied!'
								: filtersActive
									? `Copy ${filteredLines.length}`
									: 'Copy all'}
						</button>
					{/if}
					<button class="modal-close" onclick={onclose} title="Close">&times;</button>
				</div>
			</div>
			<div class="body">
				<nav class="tab-nav" aria-label="Logs">
					{#each TAB_GROUPS as group (group.label)}
						{#if group.label}<div class="group-label">{group.label}</div>{/if}
						{#each group.tabs as tab (tab)}
							<button
								class="tab"
								class:active={activeTab === tab}
								aria-current={activeTab === tab ? 'page' : undefined}
								onclick={() => switchTab(tab)}
							>
								{tabLabels[tab]}
							</button>
						{/each}
					{/each}
				</nav>
				<div class="pane">
					{#if activeTab !== 'stats'}
						<div class="filter-bar">
							<input
								class="filter-input"
								type="text"
								placeholder="Find in log…"
								bind:this={filterInput}
								bind:value={filterText}
							/>
							{#if STRUCTURED_TABS.has(activeTab)}
								<select
									class="filter-select"
									bind:value={chatFilter}
									onchange={() => (turnFilter = '')}
									title="Show only one chat's lines, to copy them for a bug report"
								>
									<option value="">All chats</option>
									{#each logChats as c (c.id)}
										<option value={c.id}>{c.title}</option>
									{/each}
								</select>
								<select class="filter-select" bind:value={turnFilter} title="Filter by agent turn">
									<option value="">All turns</option>
									{#each availableTurns as t (t)}
										<option value={t}>turn {t}</option>
									{/each}
								</select>
								<select
									class="filter-select"
									bind:value={categoryFilter}
									title="Filter by category"
								>
									<option value="">All categories</option>
									{#each availableCategories as c (c)}
										<option value={c}>{c}</option>
									{/each}
								</select>
							{/if}
							{#if filtersActive}
								<span class="filter-count">{filteredLines.length} / {logLines.length}</span>
								<button class="filter-clear" onclick={clearFilters} title="Clear filters">
									Clear
								</button>
							{/if}
						</div>
					{/if}
					<div class="log-area" bind:this={logContainer} onscroll={handleScroll}>
						{#snippet dailyTable(daily: CombinedSearchStats['daily'])}
							{@const grid = dailyGrid(daily)}
							{#if grid.days.length === 0}
								<div class="stats-empty">No searches in the last 14 days.</div>
							{:else}
								<table class="stats-table">
									<thead>
										<tr>
											<th>Day</th>
											<th>Queries</th>
											<th>All failed</th>
											{#each grid.engines as engine (engine)}
												<th>{engine}</th>
											{/each}
										</tr>
									</thead>
									<tbody>
										{#each grid.days as day (day)}
											<tr>
												<td>{day}</td>
												<td>{grid.global(day, 'total_queries')}</td>
												<td>{grid.global(day, 'all_engines_failed')}</td>
												{#each grid.engines as engine (engine)}
													{@const c = grid.cell(day, engine)}
													{#if c && c.attempts > 0}
														<td
															class={okBand(c.successes, c.attempts)}
															title={`${pct(c.successes, c.attempts)} working. Failed: ${c.fail_rate_limited} rate-limited, ${c.fail_empty} empty, ${c.fail_other} other.`}
														>
															{c.successes}/{c.attempts}
														</td>
													{:else}
														<td class="zero">—</td>
													{/if}
												{/each}
											</tr>
										{/each}
									</tbody>
								</table>
							{/if}
						{/snippet}
						{#snippet engineTable(rows: UnifiedRow[], globals: GlobalCounters)}
							{#if rows.length === 0}
								<div class="stats-empty">No engine activity recorded yet.</div>
							{:else}
								<table class="stats-table">
									<thead>
										<tr>
											<th>Engine</th>
											<th>Att</th>
											<th>OK</th>
											<th>OK%</th>
											<th>Mean ms</th>
											<th>Max ms</th>
											<th
												title="Mean time of a failed attempt. Failures before this column existed were not timed."
											>
												Fail ms
											</th>
											<th>Last OK</th>
											<th>Last fail</th>
										</tr>
									</thead>
									<tbody>
										{#each rows as r (r.engine)}
											<tr>
												<td>{r.engine}</td>
												<td>{r.attempts}</td>
												<td>{r.successes}</td>
												<td>{pct(r.successes, r.attempts)}</td>
												<td>{meanMs(r)}</td>
												<td>{r.max_latency_ms || '—'}</td>
												<td>{meanFailMs(r)}</td>
												<td>{age(r.last_success_at)}</td>
												<td>{age(r.last_failure_at)}</td>
											</tr>
										{/each}
									</tbody>
								</table>

								<table class="stats-table stats-sub">
									<thead>
										<tr>
											<th>Failures by kind</th>
											{#each FAILURE_KEYS as k (k)}
												<th>{FAILURE_LABELS[k]}</th>
											{/each}
										</tr>
									</thead>
									<tbody>
										{#each rows as r (r.engine)}
											<tr>
												<td>{r.engine}</td>
												{#each FAILURE_KEYS as k (k)}
													<td class:zero={r.failures[k] === 0}>{r.failures[k]}</td>
												{/each}
											</tr>
										{/each}
									</tbody>
								</table>

								<table class="stats-table stats-sub">
									<thead>
										<tr>
											<th>Auto-rotate</th>
											<th>First choice</th>
											<th>Fallback</th>
											<th>Fallback recovery%</th>
										</tr>
									</thead>
									<tbody>
										{#each rows as r (r.engine)}
											<tr>
												<td>{r.engine}</td>
												<td>{r.first_choice_attempts}</td>
												<td>{r.fallback_attempts}</td>
												<td>{pct(r.fallback_successes, r.fallback_attempts)}</td>
											</tr>
										{/each}
									</tbody>
								</table>
							{/if}

							<div class="stats-globals">
								<div>Total queries: <b>{globals.total_queries}</b></div>
								<div>
									Cache hits: <b>{globals.cache_hits}</b>
									{#if globals.total_queries > 0}
										<span class="muted">({pct(globals.cache_hits, globals.total_queries)})</span>
									{/if}
								</div>
								<div>All-engines failures: <b>{globals.all_engines_failed}</b></div>
								{#if globals.browser_fallbacks > 0}
									<!-- Only shown once it has happened: a permanent zero would
							     be noise for everyone not using browser-assisted search. -->
									<div>Browser-search fallbacks: <b>{globals.browser_fallbacks}</b></div>
								{/if}
							</div>
						{/snippet}

						{#if activeTab === 'stats'}
							{#if statsData}
								<div class="stats-scope">
									<h3 class="stats-heading">
										Session <span class="muted">(since app start)</span>
									</h3>
									{@render engineTable(
										statsData.session.engines.map(normalizeSession),
										statsData.session.globals
									)}
								</div>
								<div class="stats-scope">
									<h3 class="stats-heading">
										Lifetime <span class="muted">(persisted, all-time)</span>
									</h3>
									{@render engineTable(
										statsData.lifetime.engines.map(normalizeLifetime),
										lifetimeGlobalsObj(statsData.lifetime.globals)
									)}
								</div>
								<div class="stats-scope">
									<h3 class="stats-heading">
										By day <span class="muted">(last 14 days, working / tried)</span>
									</h3>
									{@render dailyTable(statsData.daily)}
								</div>
							{:else}
								<div class="log-line log-empty">{fetchError ?? 'Loading stats…'}</div>
							{/if}
						{:else if humanReadable && STRUCTURED_TABS.has(activeTab)}
							{#each filteredLines as line, i (`${activeTab}-${i}`)}
								{@const parsed = parseLine(line)}
								{#if parsed.timestamp}
									<div class="log-entry">
										<div class="entry-header">
											<span class="ts">{formatTimestamp(parsed.timestamp)}</span>
											{#if parsed.turn}<span class="turn">turn {parsed.turn}</span>{/if}
											<span class="cat">{parsed.category}</span>
											<button
												class="entry-copy"
												onclick={() =>
													copyEntry.copy(String(i), async () =>
														(await redactForReport(entryText(parsed).split('\n'))).join('\n')
													)}
												title="Copy this entry as shown"
											>
												{copyEntry.state(String(i)) === 'copied' ? 'Copied!' : 'Copy'}
											</button>
										</div>
										{#if parsed.message}
											<div class="entry-message">{parsed.message}</div>
										{/if}
										{#if parsed.pretty}
											<pre class="entry-data">{parsed.pretty}</pre>
										{/if}
									</div>
								{:else}
									<div class="log-entry"><div class="entry-message">{line}</div></div>
								{/if}
							{:else}
								<div class="log-line log-empty">
									{fetchError ??
										(filtersActive ? 'No lines match the filter.' : 'No log output yet.')}
								</div>
							{/each}
						{:else}
							{#each filteredLines as line, i (`${activeTab}-${i}`)}
								<div class="log-line">{line}</div>
							{:else}
								<div class="log-line log-empty">
									{fetchError ??
										(filtersActive ? 'No lines match the filter.' : 'No log output yet.')}
								</div>
							{/each}
						{/if}
					</div>
				</div>
			</div>
		</div>
	</div>

	<ConfirmDialog
		open={confirmingStatsReset}
		title="Reset search statistics?"
		message="Reset all lifetime search statistics? Session stats are not affected."
		confirmLabel="Reset"
		onconfirm={resetLifetimeStats}
		oncancel={() => (confirmingStatsReset = false)}
	/>
{/if}

<style>
	.backdrop {
		position: fixed;
		inset: 0;
		background: rgba(0, 0, 0, 0.5);
		z-index: 100;
		display: flex;
		align-items: center;
		justify-content: center;
	}

	.modal {
		width: min(80vw, 900px);
		height: 70vh;
		background: var(--bg-primary);
		border: 1px solid var(--border);
		border-radius: 10px;
		display: flex;
		flex-direction: column;
		overflow: hidden;
	}

	.modal-header {
		display: flex;
		align-items: center;
		justify-content: space-between;
		padding: 8px 12px;
		border-bottom: 1px solid var(--border);
		flex-shrink: 0;
	}

	.mcp-picker {
		background: var(--bg-secondary);
		border: 1px solid var(--border);
		border-radius: 6px;
		padding: 5px 8px;
		color: var(--text-secondary);
		font-size: 0.75rem;
	}
	.title {
		margin: 0;
		font-size: 0.9rem;
		font-weight: 600;
		white-space: nowrap;
	}

	.title-tab {
		color: var(--text-secondary);
		font-weight: 500;
	}

	.body {
		flex: 1;
		display: flex;
		min-height: 0;
	}

	.tab-nav {
		display: flex;
		flex-direction: column;
		gap: 2px;
		width: 120px;
		flex-shrink: 0;
		padding: 8px;
		border-right: 1px solid var(--border);
		overflow-y: auto;
	}

	.group-label {
		margin: 8px 6px 2px;
		font-size: 0.65rem;
		font-weight: 600;
		text-transform: uppercase;
		letter-spacing: 0.06em;
		color: var(--text-secondary);
	}

	.group-label:first-child {
		margin-top: 0;
	}

	.pane {
		flex: 1;
		min-width: 0;
		display: flex;
		flex-direction: column;
	}

	.tab {
		background: none;
		border: 1px solid transparent;
		border-radius: 6px;
		padding: 5px 10px;
		text-align: left;
		cursor: pointer;
		color: var(--text-secondary);
		font-size: 0.8rem;
		font-weight: 500;
	}

	.tab:hover {
		color: var(--text-primary);
		background: var(--bg-secondary);
	}

	.tab.active {
		color: var(--accent);
		border-color: var(--accent);
		background: color-mix(in srgb, var(--accent) 10%, transparent);
	}

	.header-actions {
		display: flex;
		flex-wrap: wrap;
		justify-content: flex-end;
		align-items: center;
		gap: 6px;
		min-width: 0;
	}

	.copy-btn,
	.toggle-btn {
		background: var(--bg-secondary);
		border: 1px solid var(--border);
		border-radius: 6px;
		padding: 5px 12px;
		cursor: pointer;
		color: var(--text-secondary);
		font-size: 0.75rem;
		font-weight: 500;
	}

	.copy-btn:hover,
	.toggle-btn:hover {
		color: var(--text-primary);
		border-color: var(--text-secondary);
	}

	.toggle-btn.active {
		color: var(--accent);
		border-color: var(--accent);
		background: color-mix(in srgb, var(--accent) 10%, transparent);
	}

	.filter-bar {
		display: flex;
		align-items: center;
		gap: 6px;
		padding: 6px 12px;
		border-bottom: 1px solid var(--border);
		flex-shrink: 0;
	}

	.filter-input {
		flex: 1;
		min-width: 0;
		background: var(--bg-secondary);
		border: 1px solid var(--border);
		border-radius: 6px;
		padding: 5px 10px;
		color: var(--text-primary);
		font-size: 0.75rem;
		font-family: inherit;
	}

	.filter-input:focus {
		outline: none;
		border-color: var(--accent);
	}

	.filter-select {
		background: var(--bg-secondary);
		border: 1px solid var(--border);
		border-radius: 6px;
		padding: 5px 8px;
		color: var(--text-secondary);
		font-size: 0.75rem;
		font-family: inherit;
		cursor: pointer;
		max-width: 140px;
	}

	.filter-count {
		color: var(--text-secondary);
		font-size: 0.72rem;
		white-space: nowrap;
		font-variant-numeric: tabular-nums;
	}

	.filter-clear {
		background: none;
		border: 1px solid var(--border);
		border-radius: 6px;
		padding: 4px 10px;
		cursor: pointer;
		color: var(--text-secondary);
		font-size: 0.72rem;
	}

	.filter-clear:hover {
		color: var(--text-primary);
		border-color: var(--text-secondary);
	}

	.log-area {
		flex: 1;
		overflow-y: auto;
		background: var(--code-bg);
		padding: 8px 12px;
		font-family: 'SF Mono', 'Fira Code', 'Consolas', monospace;
		font-size: 0.7rem;
		line-height: 1.5;
	}

	.log-line {
		color: #d4d4d4;
		white-space: pre-wrap;
		word-break: break-all;
	}

	.log-empty {
		color: var(--text-secondary);
		font-style: italic;
	}

	.log-entry {
		padding: 8px 0;
		border-bottom: 1px solid color-mix(in srgb, var(--border) 50%, transparent);
	}

	.log-entry:last-child {
		border-bottom: none;
	}

	.entry-header {
		display: flex;
		gap: 8px;
		align-items: baseline;
		margin-bottom: 4px;
		font-size: 0.7rem;
	}

	.entry-header .ts {
		color: var(--text-secondary);
	}

	.entry-header .turn {
		color: var(--accent);
	}

	.entry-header .cat {
		color: #4ec9b0;
		font-weight: 600;
	}

	.entry-copy {
		margin-left: auto;
		background: none;
		border: 1px solid var(--border);
		border-radius: 4px;
		padding: 1px 8px;
		cursor: pointer;
		color: var(--text-secondary);
		font-size: 0.65rem;
		opacity: 0;
	}

	.log-entry:hover .entry-copy,
	.entry-copy:focus-visible {
		opacity: 1;
	}

	.entry-copy:hover {
		color: var(--text-primary);
		border-color: var(--text-secondary);
	}

	.entry-message {
		color: #d4d4d4;
		white-space: pre-wrap;
		word-break: break-word;
		margin-bottom: 4px;
	}

	.entry-data {
		margin: 0;
		padding: 6px 8px;
		background: color-mix(in srgb, #000 25%, var(--code-bg));
		border-radius: 4px;
		color: #ce9178;
		font-family: inherit;
		font-size: inherit;
		white-space: pre-wrap;
		word-break: break-word;
		overflow-x: auto;
	}

	.stats-scope {
		padding: 8px 0 16px 0;
		border-bottom: 1px solid color-mix(in srgb, var(--border) 50%, transparent);
	}

	.stats-scope:last-child {
		border-bottom: none;
	}

	.stats-heading {
		margin: 4px 0 8px 0;
		font-size: 0.85rem;
		font-weight: 600;
		color: var(--accent);
	}

	.stats-heading .muted {
		color: var(--text-secondary);
		font-weight: 400;
		font-size: 0.75rem;
		margin-left: 4px;
	}

	.stats-table {
		width: 100%;
		border-collapse: collapse;
		font-size: 0.72rem;
		margin-bottom: 10px;
	}

	.stats-table td.ok-good {
		color: #4ec9b0;
	}

	.stats-table td.ok-warn {
		color: #d7ba7d;
	}

	.stats-table td.ok-bad {
		color: #f48771;
	}

	.stats-table.stats-sub {
		margin-top: -4px;
	}

	.stats-table th,
	.stats-table td {
		padding: 3px 8px;
		text-align: right;
		border-bottom: 1px solid color-mix(in srgb, var(--border) 30%, transparent);
	}

	.stats-table th:first-child,
	.stats-table td:first-child {
		text-align: left;
		color: #4ec9b0;
		font-weight: 500;
	}

	.stats-table th {
		color: var(--text-secondary);
		font-weight: 500;
		text-transform: none;
	}

	.stats-table td.zero {
		color: var(--text-secondary);
		opacity: 0.4;
	}

	.stats-empty {
		color: var(--text-secondary);
		font-style: italic;
		padding: 4px 0 12px 0;
	}

	.stats-globals {
		display: flex;
		gap: 18px;
		flex-wrap: wrap;
		padding: 6px 0 0 0;
		font-size: 0.75rem;
		color: var(--text-secondary);
	}

	.stats-globals b {
		color: #d4d4d4;
		font-weight: 600;
	}

	.stats-globals .muted {
		opacity: 0.7;
	}
</style>
