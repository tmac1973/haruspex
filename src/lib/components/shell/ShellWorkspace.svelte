<script lang="ts">
	import { onMount } from 'svelte';
	import { callRpc, isTauriRuntime } from '#lib/ipc/transport.ts';
	import { getLiveSettings } from '#lib/stores/settings.ts';
	import { mayUseShell } from '#lib/stores/sessionRole.svelte.ts';
	import ShellPane from '#lib/components/shell/ShellPane.svelte';
	import ShellTabStrip from '#lib/components/shell/ShellTabStrip.svelte';
	import { getActiveTab } from '#lib/stores/activeTab.svelte.ts';
	import {
		getShellSessions,
		getActiveShellId,
		ensureShellSession
	} from '#lib/stores/shell.svelte.ts';
	import { listenForReattach } from '#lib/shell/windows.ts';
	import { endShellsWithPage } from '#lib/shell/pageShells.ts';
	import type { UnlistenFn } from '@tauri-apps/api/event';

	// Default to true so the placeholder doesn't flash on a supported platform
	// (Linux/macOS) during the round-trip; the backend flips it to false on
	// unsupported platforms (Windows, until Phase 17).
	let platformSupported = $state<boolean>(true);

	const isDesktop = isTauriRuntime();
	const remoteShellAllowed = $derived(
		isDesktop || (getLiveSettings().ownerApiAllowShell && mayUseShell())
	);

	const sessions = $derived(getShellSessions());
	const activeId = $derived(getActiveShellId());

	// Make sure there's always at least one shell once the workspace is allowed.
	$effect(() => {
		if (remoteShellAllowed) ensureShellSession();
	});

	onMount(() => {
		if (remoteShellAllowed) {
			void callRpc<boolean>('shell_platform_supported')
				.then((ok) => (platformSupported = ok))
				.catch(() => (platformSupported = true));
		}
		const stopEnding = isDesktop ? undefined : endShellsWithPage();
		// Adopt shells handed back from detached windows (Desktop only).
		let unlistenReattach: UnlistenFn | null = null;
		let unmounted = false;
		if (isDesktop) {
			void listenForReattach()
				.then((un) => {
					if (unmounted) un();
					else unlistenReattach = un;
				})
				.catch((e: unknown) => console.warn('Detached shells cannot be handed back:', e));
		}
		return () => {
			unmounted = true;
			stopEnding?.();
			document.body.classList.remove('shell-tab-active');
			unlistenReattach?.();
		};
	});

	// Body class drives the Paste/Run markdown buttons (only meaningful on the
	// Shell tab). ShellWorkspace stays mounted across tab switches so the PTYs
	// survive, so track tab activation rather than mount lifecycle.
	$effect(() => {
		if (getActiveTab() === 'shell') {
			document.body.classList.add('shell-tab-active');
		} else {
			document.body.classList.remove('shell-tab-active');
		}
	});
</script>

<div class="workspace">
	{#if !remoteShellAllowed}
		<div class="platform-placeholder">
			<div class="platform-card">
				<h2>Remote shell access is disabled</h2>
				<p>
					Interactive terminal and Shell AI access from a remote browser is turned off on this host.
				</p>
				<p>
					To enable it, turn on <strong>Allow remote shell access</strong> in
					<strong>Settings → Remote control</strong> on the host computer.
				</p>
			</div>
		</div>
	{:else if !platformSupported}
		<div class="platform-placeholder">
			<div class="platform-card">
				<h2>Shell tab not available on this platform</h2>
				<p>
					Haruspex's interactive terminal + AI sidebar ships on Linux, macOS, and Windows
					(PowerShell and WSL2). This platform isn't supported, so the terminal can't start here.
				</p>
				<p>The chat and jobs tabs work normally — switch to those.</p>
			</div>
		</div>
	{:else}
		<ShellTabStrip />
		<div class="panes">
			{#each sessions as session (session.id)}
				<!-- All panes stay mounted so background PTYs and in-flight turns
				     survive; only the active one is shown. -->
				<div class="pane-host" class:hidden={session.id !== activeId}>
					<ShellPane {session} attachSessionId={session.attachPtyId ?? undefined} />
				</div>
			{/each}
		</div>
	{/if}
</div>

<style>
	.workspace {
		display: flex;
		flex-direction: column;
		flex: 1 1 auto;
		min-height: 0;
		overflow: hidden;
	}

	.panes {
		position: relative;
		display: flex;
		flex: 1 1 auto;
		min-height: 0;
		overflow: hidden;
	}

	.pane-host {
		display: flex;
		flex: 1 1 auto;
		min-width: 0;
		min-height: 0;
		overflow: hidden;
	}

	.pane-host.hidden {
		display: none;
	}

	.platform-placeholder {
		flex: 1 1 auto;
		display: flex;
		align-items: center;
		justify-content: center;
		padding: 2rem;
		overflow: auto;
	}

	.platform-card {
		max-width: 560px;
		background: var(--bg-primary);
		border: 1px solid var(--border);
		border-radius: 8px;
		padding: 1.5rem 1.75rem;
		color: var(--text-primary);
	}

	.platform-card h2 {
		margin: 0 0 0.75rem 0;
		font-size: 1.1rem;
	}

	.platform-card p {
		margin: 0.5rem 0;
		font-size: 0.9rem;
		line-height: 1.5;
		color: var(--text-secondary);
	}
</style>
