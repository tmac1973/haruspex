<script lang="ts">
	import { ioRoot } from '#lib/code/paths.ts';
	/**
	 * One session's header: its folder, git branch and pull request, where it
	 * deploys, whether it is
	 * read-only, its model (see CodeModelPicker), reasoning effort, whether its
	 * file tools reach outside its folder, helpers and
	 * MCP servers (ExtrasMenu), the repo's AGENTS.md, how full the context is, the
	 * tokens and cost so far, and its background processes.
	 */
	import { rpc } from '#lib/ipc/rpc.ts';
	import AgentsMdBadge from '#lib/components/shell/AgentsMdBadge.svelte';
	import ContextGauge from '#lib/components/ContextGauge.svelte';
	import BackgroundChip from '#lib/components/code/BackgroundChip.svelte';
	import CodeModelPicker from '#lib/components/code/CodeModelPicker.svelte';
	import RemoteModelPicker from '#lib/components/code/RemoteModelPicker.svelte';
	import { RemoteCodeSession } from '#lib/peers/remoteCodeSession.svelte.ts';
	import { peerColor } from '#lib/peers/color.ts';
	import CodeBranchControl from '#lib/components/code/CodeBranchControl.svelte';
	import DeployChip from '#lib/components/code/DeployChip.svelte';
	import { mayDeploy } from '#lib/stores/appToolchest.svelte.ts';
	import PrBadge from '#lib/components/code/PrBadge.svelte';
	import ExtrasMenu from '#lib/components/code/ExtrasMenu.svelte';
	import SessionFilesModal from '#lib/components/code/SessionFilesModal.svelte';
	import SessionUsageChip from '#lib/components/code/SessionUsageChip.svelte';
	import { folderName } from '#lib/code/sessionList.ts';
	import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
	import type { CodeSessionView } from '#lib/code/sessionView.ts';
	import { defaultEffort, getLiveSettings } from '#lib/stores/settings.ts';
	import { setRepoTrusted } from '#lib/skills/project.ts';
	import { showToast } from '#lib/stores/toasts.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';

	let { session }: { session: CodeSessionView } = $props();

	/** Another computer's session: its own models, not this computer's. */
	const remote = $derived(session instanceof RemoteCodeSession ? session : null);

	// Read live so a session following Settings re-resolves when Settings
	// changes model; the descriptor itself reads settings untracked.
	const settings = $derived(getLiveSettings());
	const descriptor = $derived.by(() => {
		void settings;
		return resolveBackendDescriptor(session.backend ?? undefined);
	});
	const effortCaps = $derived(descriptor.reasoningEffort);
	const effortLevels = $derived.by(() => {
		const levels = effortCaps?.levels ?? [];
		return session.effort && !levels.includes(session.effort)
			? [...levels, session.effort]
			: levels;
	});
	// The level a turn sends when the session picks none, else the model's own
	// default: a Model defaults level this model doesn't publish is never sent.
	const globalEffort = $derived(defaultEffort(descriptor) ?? 'model default');

	async function pickEffort(value: string) {
		try {
			await session.setEffort(value || null);
		} catch (e) {
			showToast(`Couldn't change the effort: ${errMessage(e)}`, { kind: 'error' });
		}
	}

	/** Settings → Code → Files outside the folder: what a session that hasn't chosen gets. */
	const outsideDefault = $derived(settings.codeOutsideFolder ? 'anywhere' : 'folder only');

	async function pickOutside(value: string) {
		try {
			await session.setOutsideFolder?.(value === '' ? null : value === 'anywhere');
		} catch (e) {
			showToast(`Couldn't change where files can be reached: ${errMessage(e)}`, {
				kind: 'error'
			});
		}
	}

	/** The folder's files, in a browser. */
	let browsing = $state(false);

	/** What a click on the folder does; null for another computer's session. */
	const folderAction = $derived(
		session.files
			? { hint: 'see and download its files', run: () => (browsing = true) }
			: session.capabilities.localFiles
				? { hint: 'open in the file manager', run: openFolder }
				: null
	);

	function openFolder() {
		void rpc
			.folder_open({ path: ioRoot(session.root, session.wslDistro) })
			.catch((e: unknown) =>
				showToast(`Couldn't open the folder: ${errMessage(e)}`, { kind: 'error' })
			);
	}

	function ignoreProject() {
		if (!session.projectRoot) return;
		setRepoTrusted(session.projectRoot, false);
		session.ignoreProject?.();
	}
</script>

<div class="header">
	<button
		class="folder"
		title={folderAction ? `${session.root} — ${folderAction.hint}` : session.root}
		disabled={!folderAction}
		onclick={() => folderAction?.run()}
	>
		<svg
			width="14"
			height="14"
			viewBox="0 0 24 24"
			fill="none"
			stroke="currentColor"
			stroke-width="2"
			stroke-linecap="round"
			stroke-linejoin="round"
			aria-hidden="true"
		>
			<path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"></path>
		</svg>
		<span>{folderName(session.root)}</span>
	</button>

	{#if session.capabilities.git}
		<CodeBranchControl {session} />
		{#if session.capabilities.prs && session.pr && session.git}
			<PrBadge pr={session.pr} />
		{/if}
	{/if}
	{#if session.capabilities.deploy && session.deploy && mayDeploy()}
		<DeployChip {session} deploy={session.deploy} />
	{/if}

	{#if session.peer}
		<span
			class="runs-on"
			data-testid="runs-on-badge"
			style="border-color: {peerColor(session.peer.id)}"
			title="Its turns, files and models are on {session.peer
				.name}. Settings → Remote control → Other computers."
		>
			Runs on {session.peer.name}
		</span>
	{/if}

	{#if session.readOnly}
		<span
			class="read-only"
			data-testid="read-only-badge"
			title="This fork shares its folder with the session it came from, so it only reads: it can't write or edit files, every command asks first, and nothing runs in the background. Fork into a new worktree to make changes."
		>
			Read-only
		</span>
	{/if}

	{#if remote}
		<RemoteModelPicker session={remote} />
	{:else}
		<CodeModelPicker {session} />
	{/if}

	<select
		class="pick"
		aria-label="Reasoning effort"
		title={effortCaps
			? 'How hard the model thinks. Applies from the next message.'
			: 'This model publishes no effort levels.'}
		value={session.effort ?? ''}
		disabled={session.busy || effortLevels.length === 0}
		onchange={(e) => pickEffort(e.currentTarget.value)}
	>
		<option value="">Effort: default ({globalEffort})</option>
		{#each effortLevels as level (level)}
			<option value={level}>Effort: {level}</option>
		{/each}
	</select>

	{#if session.setOutsideFolder}
		<select
			class="pick"
			aria-label="Files outside the folder"
			title="Whether the agent's file tools may read and write files outside {session.root}. Applies from the next message. Settings → Code → Files outside the folder sets the default."
			value={session.outsideFolder == null ? '' : session.outsideFolder ? 'anywhere' : 'folder'}
			onchange={(e) => pickOutside(e.currentTarget.value)}
		>
			<option value="">Files: default ({outsideDefault})</option>
			<option value="folder">Files: folder only</option>
			<option value="anywhere">Files: anywhere</option>
		</select>
	{/if}

	{#if session.capabilities.helpers}
		<ExtrasMenu {session} />
	{/if}

	<span class="spacer"></span>

	{#if session.agentsMd}
		<AgentsMdBadge
			agentsMd={session.agentsMd}
			root={session.projectRoot}
			onIgnore={ignoreProject}
		/>
	{/if}
	{#if session.usage}
		<ContextGauge
			promptTokens={session.usage.promptTokens}
			contextSize={session.usage.contextSize}
			label="This session"
			compact
		/>
	{/if}
	<SessionUsageChip totals={session.totals} />
	<BackgroundChip {session} />
</div>

{#if browsing && session.files}
	<SessionFilesModal {session} files={session.files} onclose={() => (browsing = false)} />
{/if}

<style>
	.header {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px;
		padding: 6px 12px;
		border-bottom: 1px solid var(--border);
		background: var(--bg-primary);
		flex: 0 0 auto;
	}

	.folder {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		appearance: none;
		background: none;
		border: 1px solid transparent;
		border-radius: 6px;
		padding: 3px 6px;
		font-size: 0.82rem;
		font-weight: 600;
		color: var(--text-primary);
		cursor: pointer;
	}

	.folder:disabled {
		cursor: default;
	}

	.folder:hover:enabled {
		border-color: var(--border);
		background: var(--bg-secondary);
	}

	.folder svg {
		color: var(--accent);
	}

	.runs-on,
	.read-only {
		padding: 2px 7px;
		font-size: 0.7rem;
		font-weight: 600;
		border: 1px solid var(--border-strong);
		border-radius: 999px;
		color: var(--text-secondary);
		cursor: default;
	}

	.pick {
		max-width: 220px;
		padding: 3px 6px;
		font-size: 0.76rem;
		border: 1px solid var(--border-strong);
		border-radius: 6px;
		background: var(--bg-input);
		color: var(--text-primary);
		color-scheme: light dark;
	}

	.pick:disabled {
		opacity: 0.6;
	}

	.spacer {
		flex: 1;
	}
</style>
