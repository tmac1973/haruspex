<script lang="ts">
	/**
	 * Runs a catalog entry's guided setup, one step at a time.
	 *
	 * Renders the four step kinds generically — adding a server to the catalog
	 * must never require a code change, so nothing here knows what GitHub or
	 * Google are. Progress is persisted after every step (see `mcpSetup.ts`):
	 * Google's OAuth detour takes long enough that people close the app in the
	 * middle of it, and restarting from step one is where they give up.
	 */
	import { rpc } from '#lib/ipc/rpc.ts';
	import { openInBrowser } from '#lib/utils/openInBrowser.ts';
	import { untrack } from 'svelte';
	import { invoke } from '@tauri-apps/api/core';
	import { callRpc, isTauriRuntime } from '#lib/ipc/transport.ts';
	import { open as openFileDialog } from '@tauri-apps/plugin-dialog';
	import { getSettings, mcpServersSaved } from '#lib/stores/settings.ts';
	import type { SetupStep } from '#lib/ipc/gen/SetupStep.ts';
	import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
	import {
		clearSetupProgress,
		isSetupComplete,
		isStepSatisfied,
		resumeIndex,
		saveStepIndex,
		setupStateOf,
		stepLabel
	} from '#lib/stores/mcpSetup.ts';
	import { pickAndInstallAddon } from '#lib/stores/mcpAddon.ts';
	import { hasMcpSecret, storeMcpSecret } from '#lib/stores/mcpSecrets.ts';
	import { errMessage } from '#lib/utils/error.ts';

	interface Props {
		config: McpServerConfig;
		steps: SetupStep[];
		onchange: (next: McpServerConfig) => void;
		/** Receives the finished config, so the caller need not wait for the
		 * prop to come back round before acting on it. */
		ondone: (finished: McpServerConfig) => void;
		oncancel: () => void;
	}

	const { config, steps, onchange, ondone, oncancel }: Props = $props();

	let filesPlaced = $state<string[]>([]);
	let commandsRun = $state<number[]>([]);
	// Computed once, deliberately. Recomputing as the user fills a secret in
	// would move the wizard under them mid-keystroke, which is why the props
	// are read untracked rather than through a derived.
	let index = $state(untrack(() => resumeIndex(steps, config.id, setupStateOf(config, [], []))));
	let commandOutput = $state('');
	let running = $state(false);
	let error = $state<string | null>(null);

	const setupState = $derived(setupStateOf(config, filesPlaced, commandsRun));
	const addonProjects = $derived(config.addonProjects ?? []);
	const step = $derived(steps[index] ?? null);
	const canAdvance = $derived(step !== null && isStepSatisfied(step, setupState, index));
	const complete = $derived(isSetupComplete(steps, setupState));

	/** A secret being typed, per key. Stored when the field loses focus. */
	let drafts = $state<Record<string, string>>({});

	async function saveSecret(key: string): Promise<void> {
		const value = (drafts[key] ?? '').trim();
		if (!value) return;
		try {
			onchange(await storeMcpSecret(config, key, value));
			drafts = { ...drafts, [key]: '' };
		} catch (e) {
			error = `Could not save it: ${errMessage(e)}`;
		}
	}

	function advance(): void {
		const next = index + 1;
		index = next;
		saveStepIndex(config.id, next);
		if (next >= steps.length) finish();
	}

	function back(): void {
		index = Math.max(0, index - 1);
		saveStepIndex(config.id, index);
	}

	function finish(): void {
		// setupComplete is what makes the server startable at all, so it is set
		// from the same check the wizard shows — not from "the user reached the
		// last screen", which they can do with a step left unsatisfied behind
		// them if settings changed underneath.
		const finished = { ...config, setupComplete: isSetupComplete(steps, setupState) };
		onchange(finished);
		clearSetupProgress(config.id);
		ondone(finished);
	}

	async function pickFile(filename: string): Promise<void> {
		error = null;
		try {
			const picked = await openFileDialog({ multiple: false, directory: false });
			if (typeof picked !== 'string') return;
			await invoke('mcp_place_setup_file', {
				serverId: config.id,
				sourcePath: picked,
				filename
			});
			filesPlaced = [...filesPlaced, filename];
		} catch (e) {
			error = errMessage(e);
		}
	}

	async function installAddon(): Promise<void> {
		error = null;
		running = true;
		commandOutput = '';
		try {
			const done = await pickAndInstallAddon(config, index);
			if (!done) return;
			onchange(done.next);
			commandOutput = `Added to ${done.installedAt}`;
		} catch (e) {
			error = errMessage(e);
		} finally {
			running = false;
		}
	}

	async function runCommand(args: string[]): Promise<void> {
		error = null;
		running = true;
		commandOutput = '';
		try {
			commandOutput = isTauriRuntime()
				? await rpc.mcp_run_setup_command({
						config,
						args,
						// A setup command is usually a sign-in that talks to the service.
						proxy: getSettings().proxy
					})
				: // A browser names the step; the host runs the catalog's command
					// for the server Settings holds, with the stored proxy.
					await mcpServersSaved().then(() =>
						callRpc<string>('mcp_run_setup_command', { serverId: config.id, step: index })
					);
			commandsRun = [...commandsRun, index];
		} catch (e) {
			error = errMessage(e);
			commandOutput = errMessage(e);
		} finally {
			running = false;
		}
	}
</script>

<div class="wizard">
	<ol class="steps">
		{#each steps as s, i (i)}
			<li class:done={i < index} class:current={i === index}>{stepLabel(s)}</li>
		{/each}
	</ol>

	{#if step}
		<div class="step-body">
			{#if step.kind === 'instruction'}
				<h4>{step.title}</h4>
				<p>{step.text}</p>
				{#if step.link}
					<button
						type="button"
						class="link-button"
						onclick={() => step.link && void openInBrowser(step.link)}
					>
						Open in your browser
					</button>
				{/if}
			{:else if step.kind === 'secret'}
				<h4>{step.label}</h4>
				{#if step.help}<p class="help">{step.help}</p>{/if}
				<input
					type="password"
					value={drafts[step.key] ?? ''}
					oninput={(e) => (drafts = { ...drafts, [step.key]: e.currentTarget.value })}
					onblur={() => saveSecret(step.key)}
					placeholder={hasMcpSecret(config, step.key) ? 'Saved' : step.label}
				/>
			{:else if step.kind === 'file'}
				<h4>{step.label}</h4>
				{#if step.help}<p class="help">{step.help}</p>{/if}
				<button type="button" onclick={() => pickFile(step.filename)}>
					{filesPlaced.includes(step.filename) ? 'Choose a different file' : 'Choose file…'}
				</button>
				{#if filesPlaced.includes(step.filename)}
					<p class="help">Copied in as {step.filename}.</p>
				{/if}
			{:else if step.kind === 'addon'}
				<h4>{step.label}</h4>
				{#if step.help}<p class="help">{step.help}</p>{/if}
				<button type="button" disabled={running} onclick={installAddon}>
					{running
						? 'Installing…'
						: addonProjects.length > 0
							? 'Add to another project…'
							: 'Choose project folder…'}
				</button>
				{#if addonProjects.length > 0}
					<ul class="projects">
						{#each addonProjects as dir (dir)}
							<li>{dir}</li>
						{/each}
					</ul>
				{/if}
				{#if commandOutput}
					<pre class="output">{commandOutput}</pre>
				{/if}
			{:else if step.kind === 'command'}
				<h4>{step.label}</h4>
				{#if step.help}<p class="help">{step.help}</p>{/if}
				<button type="button" disabled={running} onclick={() => runCommand(step.args)}>
					{running ? 'Running…' : commandsRun.includes(index) ? 'Run again' : 'Run'}
				</button>
				{#if commandOutput}
					<pre class="output">{commandOutput}</pre>
				{/if}
			{/if}
		</div>
	{:else}
		<p>Setup finished.</p>
	{/if}

	{#if error}<p class="error">{error}</p>{/if}

	<div class="actions">
		<button type="button" onclick={oncancel}>Close</button>
		<button type="button" disabled={index === 0} onclick={back}>Back</button>
		{#if index >= steps.length - 1}
			<button type="button" disabled={!complete} onclick={finish}>Finish</button>
		{:else}
			<button type="button" disabled={!canAdvance} onclick={advance}>Next</button>
		{/if}
	</div>
	{#if !canAdvance && step}
		<p class="help" title="Progress is saved if you close the app.">Fill this in to continue.</p>
	{/if}
</div>

<style>
	.projects {
		list-style: none;
		padding: 0;
		margin: 0.5rem 0 0;
		font-size: 0.85em;
		color: var(--text-secondary, #a8a29e);
		word-break: break-all;
	}
	.steps {
		display: flex;
		flex-wrap: wrap;
		gap: 0.5rem;
		list-style: none;
		padding: 0;
		font-size: 0.85em;
		color: var(--text-secondary, #a8a29e);
	}
	.steps .current {
		color: var(--accent, #14b8a6);
		font-weight: 600;
	}
	.steps .done {
		text-decoration: line-through;
	}
	.step-body {
		margin: 0.75rem 0;
	}
	.help {
		font-size: 0.85em;
		color: var(--text-secondary, #a8a29e);
	}
	.error {
		color: var(--danger, #ef4444);
	}
	.output {
		max-height: 12rem;
		overflow: auto;
		font-size: 0.8em;
		white-space: pre-wrap;
	}
	.actions {
		display: flex;
		gap: 0.5rem;
	}
	.link-button {
		background: none;
		border: none;
		padding: 0;
		color: var(--accent, #14b8a6);
		cursor: pointer;
	}
</style>
