<script lang="ts">
	/**
	 * The session header's Extras menu: which helpers (Settings → Code →
	 * Helpers) and MCP servers (Settings → MCP servers) this session offers its
	 * agent, plus — with the 3D helper on — the model its `delegate_3d` hands
	 * work to. Hidden while neither has any entries. Applies from the next turn.
	 */
	import type { BackendOverride } from '#lib/api.ts';
	import {
		helpers,
		sessionHelpers,
		storedHelperIds,
		type HelperDef
	} from '#lib/helpers/registry.ts';
	import '#lib/helpers/index.ts';
	import { codeSessionMcpServers } from '#lib/agent/tools/_mcpNames.ts';
	import { mcpState } from '#lib/stores/mcpServers.svelte.ts';
	import DelegateModelPicker from '#lib/helpers/three/DelegateModelPicker.svelte';
	import {
		delegate3dConfig,
		sessionDelegateBackend,
		withSessionDelegate
	} from '#lib/helpers/three/delegateConfig.ts';
	import { overrideModelLabel } from '#lib/code/backends.ts';
	import type { SessionHelperConfig } from '#lib/code/db.ts';
	import type { CodeSessionView } from '#lib/code/sessionView.ts';
	import { getLiveSettings, startableMcpServers } from '#lib/stores/settings.ts';
	import { isRemoteBrowser } from '#lib/ipc/transport.ts';
	import { showToast } from '#lib/stores/toasts.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';

	let { session }: { session: CodeSessionView } = $props();

	// Read live so the menu follows Settings → Code and Settings → MCP servers.
	const settings = $derived(getLiveSettings());
	const helperList = helpers();
	/** What the session chose, even a helper that can't work yet. */
	const helpersChosen = $derived.by(() => {
		void settings;
		return new Set(sessionHelpers(session.helpers ?? null).map((h) => h.id));
	});
	/** The helpers that can't work yet, or not from a browser, each with why. */
	const helpersMissing = $derived.by(() => {
		void settings;
		return new Map(
			helperList.flatMap((h) => {
				const missing =
					h.missing?.() ??
					(h.needsWindow && isRemoteBrowser() ? 'Works only in the desktop app.' : null);
				return missing ? [[h.id, missing] as const] : [];
			})
		);
	});
	const helpersOn = $derived(new Set([...helpersChosen].filter((id) => !helpersMissing.has(id))));
	const mcpList = $derived.by(() => {
		void settings;
		return [...startableMcpServers()].sort((a, b) => a.label.localeCompare(b.label));
	});
	const mcpOn = $derived.by(() => {
		void settings;
		return new Set(codeSessionMcpServers(session.mcpServers ?? null).map((s) => s.id));
	});
	const count = $derived(helpersOn.size + mcpOn.size);
	const custom = $derived(
		(session.helpers ?? null) !== null || (session.mcpServers ?? null) !== null
	);

	let open = $state(false);
	let wrap = $state<HTMLElement>();

	// The 3D delegate: the session's own model (null: none here), else Settings'.
	const has3d = $derived(helpersOn.has('3d') && !!session.setSessionHelperConfig);
	const ownDelegate = $derived(sessionDelegateBackend(session.helperConfig ?? null));
	const delegate = $derived.by(() => {
		void settings;
		return delegate3dConfig(session.helperConfig ?? null).backend;
	});
	const delegateLabel = $derived(delegate ? overrideModelLabel(delegate).label : 'None');
	let picking = $state(false);

	/** A model or null (none) for this session; undefined goes back to Settings. */
	async function storeDelegate(backend: BackendOverride | null | undefined) {
		picking = false;
		const current = $state.snapshot(session.helperConfig ?? null) as SessionHelperConfig | null;
		try {
			await session.setSessionHelperConfig?.(withSessionDelegate(current, backend));
		} catch (e) {
			showToast(`Couldn't change the 3D delegate: ${errMessage(e)}`, { kind: 'error' });
		}
	}

	function openPicker() {
		open = false;
		picking = true;
	}

	async function store(ids: string[] | null) {
		try {
			await session.setSessionHelpers?.(ids);
		} catch (e) {
			showToast(`Couldn't change the helpers: ${errMessage(e)}`, { kind: 'error' });
		}
	}

	function toggleHelper(id: string, on: boolean) {
		void store(
			storedHelperIds(
				new Set(
					helperList.filter((h) => (h.id === id ? on : helpersChosen.has(h.id))).map((h) => h.id)
				)
			)
		);
	}

	function helperTitle(h: HelperDef): string {
		if (h.writes && session.readOnly) return 'This session is read-only.';
		return helpersMissing.get(h.id) ?? h.tooltip;
	}

	async function storeMcp(ids: string[] | null) {
		try {
			await session.setSessionMcpServers?.(ids);
		} catch (e) {
			showToast(`Couldn't change MCP servers: ${errMessage(e)}`, { kind: 'error' });
		}
	}

	function toggleMcp(id: string, on: boolean) {
		const next = mcpList.filter((s) => (s.id === id ? on : mcpOn.has(s.id))).map((s) => s.id);
		void storeMcp(next);
	}

	function mcpHint(id: string): string | null {
		const status = mcpState(id).status.type;
		const parts: string[] = [];
		if (status === 'Starting') parts.push('starting…');
		else if (status === 'Error') parts.push('failed');
		else if (status !== 'Ready') parts.push('stopped');
		if (session.readOnly) parts.push('read-only only');
		return parts.length ? parts.join(' · ') : null;
	}

	async function useDefaults() {
		if ((session.helpers ?? null) !== null) await store(null);
		if ((session.mcpServers ?? null) !== null) await storeMcp(null);
	}

	function closeOutside(e: MouseEvent) {
		if (open && wrap && !wrap.contains(e.target as Node)) open = false;
	}

	function onKey(e: KeyboardEvent) {
		if (open && e.key === 'Escape') open = false;
	}
</script>

<svelte:window onclick={closeOutside} onkeydown={onKey} />

{#if helperList.length > 0 || mcpList.length > 0}
	<span class="wrap" bind:this={wrap}>
		<button
			class="pick"
			aria-expanded={open}
			title="Helpers and MCP servers the agent can use. Applies from the next message."
			onclick={() => (open = !open)}
		>
			Extras: {count} ▾
		</button>
		{#if open}
			<div class="panel" role="dialog" aria-label="Extras">
				{#if helperList.length > 0}
					<div class="heading" title="Tools for this session's agent (Settings → Code → Helpers).">
						Helpers
					</div>
					{#each helperList as h (h.id)}
						<label class="item" title={helperTitle(h)}>
							<input
								type="checkbox"
								checked={helpersOn.has(h.id)}
								disabled={session.busy ||
									(h.writes && session.readOnly) ||
									helpersMissing.has(h.id)}
								onchange={(ev) => toggleHelper(h.id, ev.currentTarget.checked)}
							/>
							<span>{h.label}</span>
						</label>
					{/each}
				{/if}
				{#if has3d}
					<div class="heading" title="The model delegate_3d hands 3D assets to in this session.">
						3D delegate
					</div>
					<div class="delegate">
						<span
							class="delegate-model"
							title={ownDelegate === undefined
								? 'From Settings → Code → Helpers → 3D.'
								: 'Set for this session only.'}
						>
							{delegateLabel}{ownDelegate === undefined ? '' : ' · this session'}
						</span>
						<button class="change" onclick={openPicker}>Change…</button>
					</div>
				{/if}
				{#if mcpList.length > 0}
					<div class="heading" title="Master-enabled servers from Settings → MCP servers.">
						MCP servers
					</div>
					{#each mcpList as s (s.id)}
						{@const hint = mcpHint(s.id)}
						<label
							class="item"
							title={session.readOnly
								? 'This session is read-only: only read-only tools from this server are offered.'
								: 'Applies from the next message.'}
						>
							<input
								type="checkbox"
								checked={mcpOn.has(s.id)}
								disabled={session.busy}
								onchange={(ev) => toggleMcp(s.id, ev.currentTarget.checked)}
							/>
							<span class="label">{s.label}</span>
							{#if hint}
								<span class="hint">{hint}</span>
							{/if}
						</label>
					{/each}
				{/if}
				<button
					class="defaults"
					disabled={session.busy || !custom}
					title="Follow the defaults in Settings → Code → Helpers and Settings → MCP servers."
					onclick={() => void useDefaults()}
				>
					Use defaults
				</button>
			</div>
		{/if}
	</span>
	{#if picking}
		<DelegateModelPicker
			title="3D delegate for this session"
			current={ownDelegate}
			onchoose={(b) => void storeDelegate(b)}
			onusesettings={() => void storeDelegate(undefined)}
			onclose={() => (picking = false)}
		/>
	{/if}
{/if}

<style>
	.wrap {
		position: relative;
	}

	.pick {
		padding: 3px 6px;
		font-size: 0.76rem;
		border: 1px solid var(--border-strong);
		border-radius: 6px;
		background: var(--bg-input);
		color: var(--text-primary);
		cursor: pointer;
		white-space: nowrap;
	}

	.panel {
		position: absolute;
		left: 0;
		top: calc(100% + 6px);
		z-index: 50;
		min-width: 200px;
		max-height: 360px;
		overflow-y: auto;
		padding: 6px;
		display: flex;
		flex-direction: column;
		gap: 2px;
		background: var(--bg-primary);
		border: 1px solid var(--border);
		border-radius: 8px;
		box-shadow: 0 8px 22px rgba(0, 0, 0, 0.25);
	}

	.heading {
		padding: 4px 6px 2px;
		font-size: 0.7rem;
		font-weight: 600;
		text-transform: uppercase;
		letter-spacing: 0.04em;
		color: var(--text-secondary);
	}

	.heading:not(:first-child) {
		margin-top: 4px;
		border-top: 1px solid var(--border);
		padding-top: 8px;
	}

	.item {
		display: flex;
		align-items: center;
		gap: 6px;
		padding: 4px 6px;
		border-radius: 5px;
		font-size: 0.8rem;
		cursor: pointer;
	}

	.item:has(input:disabled) {
		opacity: 0.55;
		cursor: default;
	}

	.item:hover {
		background: var(--bg-secondary);
	}

	.label {
		flex: 1;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.hint {
		margin-left: auto;
		font-size: 0.72rem;
		color: var(--text-secondary);
		white-space: nowrap;
	}

	.delegate {
		display: flex;
		align-items: center;
		gap: 8px;
		padding: 4px 6px;
		font-size: 0.8rem;
	}

	.delegate-model {
		flex: 1;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.change {
		padding: 2px 6px;
		font-size: 0.74rem;
		border: 1px solid var(--border-strong);
		border-radius: 5px;
		background: var(--bg-input);
		color: var(--text-primary);
		cursor: pointer;
	}

	.defaults {
		margin-top: 4px;
		padding: 4px 6px;
		font-size: 0.76rem;
		text-align: left;
		background: none;
		border: none;
		border-top: 1px solid var(--border);
		color: var(--text-secondary);
		cursor: pointer;
	}

	.defaults:disabled {
		opacity: 0.5;
		cursor: default;
	}
</style>
