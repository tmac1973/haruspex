<script lang="ts">
	/**
	 * Settings → Code: how the coding agent runs commands, in the Code tab and
	 * in the Shell's Full access. The keys predate the Code tab and kept their
	 * names when they moved here from Settings → Shell.
	 */
	import InstanceOnly from '#lib/components/settings/InstanceOnly.svelte';
	import {
		clampStepLimit,
		getSettings,
		MAX_MAX_ITERATIONS,
		MIN_MAX_ITERATIONS,
		updateSettings
	} from '#lib/stores/settings.ts';
	import { clampInt } from '#lib/utils/clampInt.ts';
	import { agentPowershell } from '#lib/code/powershell.ts';
	import type { AgentPowershell } from '#lib/ipc/gen/AgentPowershell.ts';
	import { onMount } from 'svelte';
	import { isTauriRuntime } from '#lib/ipc/transport.ts';
	import AppToolchestSection from '#lib/components/settings/AppToolchestSection.svelte';
	import ProjectsFolderSetting from '#lib/components/settings/ProjectsFolderSetting.svelte';
	import HelpersSection from '#lib/components/settings/HelpersSection.svelte';

	let codeRunCommandTimeoutSecs = $state(getSettings().codeRunCommandTimeoutSecs);
	let codeMaxIterations = $state(getSettings().codeMaxIterations);
	let codeMaxIterationsEnabled = $state(getSettings().codeMaxIterationsEnabled);
	let codeAutoApprove = $state(getSettings().codeAutoApprove);
	let codeOutsideFolder = $state(getSettings().codeOutsideFolder);
	let codePrFixTries = $state(getSettings().codePrFixTries);
	let codeBgLogCapMb = $state(getSettings().codeBgLogCapMb);
	let codeSubtasks = $state(getSettings().codeSubtasks);
	let codeSubtaskMaxRounds = $state(getSettings().codeSubtaskMaxRounds);
	let codeStorePowershell = $state(getSettings().codeStorePowershell);
	let codeCustomSystemPrompt = $state(getSettings().codeCustomSystemPrompt);
	/** Windows: what the agent's PowerShell is; the Store option shows only where it applies. */
	let powershell = $state<AgentPowershell | null>(null);

	onMount(async () => {
		// Which shell this computer runs is set here (`shellBinary` is refused from a browser).
		if (isTauriRuntime()) powershell = await agentPowershell();
	});

	function persistTimeout() {
		codeRunCommandTimeoutSecs = clampInt(codeRunCommandTimeoutSecs, 5, 1800);
		updateSettings({ codeRunCommandTimeoutSecs });
	}
	function persistMaxIterations() {
		codeMaxIterations = clampStepLimit(codeMaxIterations, 40);
		updateSettings({ codeMaxIterations });
	}
	function persistMaxIterationsEnabled() {
		updateSettings({ codeMaxIterationsEnabled });
	}
	function persistFixTries() {
		codePrFixTries = clampInt(codePrFixTries, 1, 10);
		updateSettings({ codePrFixTries });
	}
	function persistAutoApprove() {
		updateSettings({ codeAutoApprove });
	}
	function persistOutsideFolder() {
		updateSettings({ codeOutsideFolder });
	}
	async function persistStorePowershell() {
		updateSettings({ codeStorePowershell });
		powershell = await agentPowershell();
	}
	function persistSubtasks() {
		updateSettings({ codeSubtasks });
	}
	function persistSubtaskRounds() {
		codeSubtaskMaxRounds = clampInt(codeSubtaskMaxRounds, 5, 200);
		updateSettings({ codeSubtaskMaxRounds });
	}
	const customSystemPromptPlaceholder = 'e.g. "Prefer small commits. Use pnpm, not npm."';
	function persistCustomSystemPrompt() {
		updateSettings({ codeCustomSystemPrompt });
	}
	function persistLogCap() {
		codeBgLogCapMb = clampInt(codeBgLogCapMb, 1, 1024);
		updateSettings({ codeBgLogCapMb });
	}
</script>

<ProjectsFolderSetting />

<InstanceOnly>
	<AppToolchestSection />
</InstanceOnly>

<InstanceOnly>
	<section class="settings-section">
		<h2>run_command timeout</h2>
		<label
			class="row"
			title="The model can set a longer limit for a slow build or test. Servers and watchers should run in the background instead. 5–1800 seconds."
		>
			<input
				type="number"
				min="5"
				max="1800"
				step="5"
				bind:value={codeRunCommandTimeoutSecs}
				onblur={persistTimeout}
				onkeydown={(e) => e.key === 'Enter' && persistTimeout()}
			/>
			<span>seconds</span>
		</label>
		<p class="help">How long one command may run before it is stopped.</p>
	</section>
</InstanceOnly>

<section class="settings-section">
	<h2>Max steps per task</h2>
	<label class="toggle-row">
		<input
			type="checkbox"
			bind:checked={codeMaxIterationsEnabled}
			onchange={persistMaxIterationsEnabled}
		/>
		<span>Limit steps per task</span>
	</label>
	<label
		class="row"
		title="Each tool call or model reply is a step. {MIN_MAX_ITERATIONS}–{MAX_MAX_ITERATIONS}."
	>
		<input
			type="number"
			min={MIN_MAX_ITERATIONS}
			max={MAX_MAX_ITERATIONS}
			step="1"
			disabled={!codeMaxIterationsEnabled}
			bind:value={codeMaxIterations}
			onblur={persistMaxIterations}
			onkeydown={(e) => e.key === 'Enter' && persistMaxIterations()}
		/>
		<span>steps</span>
	</label>
	<p class="help">
		When off, the agent runs until finished (pausing only if stuck). When on, it pauses at this step
		count to ask whether to continue or wrap up.
	</p>
</section>

<InstanceOnly>
	<section class="settings-section">
		<h2>Auto-fix tries</h2>
		<label
			class="row"
			title="With Auto-fix on for a session's pull request, a failed check or a merge conflict wakes the session to fix it. After this many turns at one problem, Auto-fix turns itself off and tells you. Comments don't count. 1–10."
		>
			<input
				type="number"
				min="1"
				max="10"
				bind:value={codePrFixTries}
				onblur={persistFixTries}
				onkeydown={(e) => e.key === 'Enter' && persistFixTries()}
			/>
			<span>turns</span>
		</label>
		<p class="help">How many times Auto-fix tries one problem before it stops.</p>
	</section>
</InstanceOnly>

<InstanceOnly>
	<section class="settings-section">
		<h2>Subtasks</h2>
		<label
			class="row"
			title="The agent can hand a self-contained part of a task to a sub-agent that starts with a fresh context and reports back. Several run at once when Settings → Inference → Parallel streams allows it. Read-only sub-agents read and search. With Read and write, a sub-agent can also change files in its own copy of the project (git repositories only), and its changes are applied when it finishes. Sub-agents never ask you anything; their commands follow the session's approval rules. Autonomous coding jobs use read-only sub-agents under this setting too."
		>
			<select bind:value={codeSubtasks} onchange={persistSubtasks}>
				<option value="off">Off</option>
				<option value="read">Read only</option>
				<option value="write">Read and write</option>
			</select>
		</label>
		<p class="help">Let the agent hand parts of a task to sub-agents.</p>
	</section>
</InstanceOnly>

<InstanceOnly>
	{#if codeSubtasks !== 'off'}
		<section class="settings-section">
			<h2>Subtask steps</h2>
			<label
				class="row"
				title="Each model call a sub-agent makes is a step. At the limit it stops and reports what it has. Raise it if subtasks run out before they finish. The 3D delegate has its own limit in Settings → Code → Helpers → 3D. 5–200."
			>
				<input
					type="number"
					min="5"
					max="200"
					step="5"
					bind:value={codeSubtaskMaxRounds}
					onblur={persistSubtaskRounds}
					onkeydown={(e) => e.key === 'Enter' && persistSubtaskRounds()}
				/>
				<span>steps</span>
			</label>
			<p class="help">How many steps a subtask takes before it has to report.</p>
		</section>
	{/if}
</InstanceOnly>

<HelpersSection />

<InstanceOnly>
	<section class="settings-section">
		<h2>Background log size</h2>
		<label
			class="row"
			title="Each command the agent starts in the background in the Code tab keeps its output in a log. Past this size the oldest output is dropped. Applies to commands started after a change. 1–1024 MB."
		>
			<input
				type="number"
				min="1"
				max="1024"
				step="1"
				bind:value={codeBgLogCapMb}
				onblur={persistLogCap}
				onkeydown={(e) => e.key === 'Enter' && persistLogCap()}
			/>
			<span>MB per process</span>
		</label>
		<p class="help">The most output a background process keeps.</p>
	</section>
</InstanceOnly>

<InstanceOnly>
	{#if powershell?.store_pwsh}
		<section class="settings-section">
			<h2>PowerShell 7 from the Microsoft Store</h2>
			<label
				class="toggle-row"
				title="Windows runs the Store's PowerShell 7 outside Haruspex's control: Stop and the time limit may leave what a command started running, and Settings → Shell → Memory limit doesn't apply. Off, commands in a Windows folder run in Windows PowerShell 5.1. To have both, install PowerShell 7 with: winget install Microsoft.PowerShell"
			>
				<input
					type="checkbox"
					bind:checked={codeStorePowershell}
					onchange={() => void persistStorePowershell()}
				/>
				<span>Run commands in a Windows folder with it instead of Windows PowerShell 5.1</span>
			</label>
			<p class="help">
				Stop and the memory limit don't fully reach it. <code>
					winget install Microsoft.PowerShell
				</code>
				gives you PowerShell 7 without that.
			</p>
		</section>
	{/if}
</InstanceOnly>

<section class="settings-section">
	<h2>Additional system prompt</h2>
	<textarea
		aria-label="Additional system prompt"
		rows="6"
		title="Appended to the coding agent's built-in system prompt, before the project's AGENTS.md, for every new turn in the Code tab. Clear the box to go back to the defaults. Settings → Chat has its own."
		bind:value={codeCustomSystemPrompt}
		onblur={persistCustomSystemPrompt}
		placeholder={customSystemPromptPlaceholder}></textarea>
	<p class="help">Your own instructions for every Code session.</p>
</section>

<InstanceOnly>
	<section class="settings-section danger" class:enabled={codeAutoApprove}>
		<h2>Auto-approve commands</h2>
		<label
			class="toggle-row"
			title="When off, a command the risk check flags (sudo, destructive deletes, a pipe to a shell) asks first. A command that reaches outside the project always asks. Tools of MCP servers have their own approvals; only App Toolchest's app_exec follows this, on the session's own app until it is published."
		>
			<input type="checkbox" bind:checked={codeAutoApprove} onchange={persistAutoApprove} />
			<span>Run risk-flagged commands without prompting</span>
		</label>
		<p class="help">Only turn this on if you fully trust the model on this machine.</p>
	</section>

	<section class="settings-section danger" class:enabled={codeOutsideFolder}>
		<h2>Files outside the folder</h2>
		<label
			class="toggle-row"
			title="When off, the agent's file tools only read and write inside the session's folder. When on, they take any path on this computer. A session can choose for itself from its Extras menu. Commands that touch Haruspex's own data still ask first."
		>
			<input type="checkbox" bind:checked={codeOutsideFolder} onchange={persistOutsideFolder} />
			<span>Let sessions read and write files outside their folder</span>
		</label>
		<p class="help">The default for new and existing sessions.</p>
	</section>
</InstanceOnly>

<style>
	section.danger.enabled {
		border-color: var(--error-text);
	}

	.help {
		color: var(--text-secondary);
		font-size: 0.85rem;
		line-height: 1.45;
		margin: 8px 0 0;
	}

	input[type='number'] {
		width: 70px;
		padding: 6px 8px;
		border: 1px solid var(--border-strong);
		border-radius: 7px;
		background: var(--bg-input);
		color: var(--text-primary);
		font-size: 0.9rem;
		outline: none;
	}

	input[type='number']:focus {
		border-color: var(--accent);
	}

	input[type='number']:disabled {
		opacity: 0.55;
		cursor: not-allowed;
	}

	.toggle-row + .row {
		margin-top: 10px;
	}

	textarea {
		width: 100%;
		min-height: 80px;
		padding: 8px 12px;
		border: 1px solid var(--border-strong);
		border-radius: 7px;
		background: var(--bg-input);
		color: var(--text-primary);
		font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace);
		font-size: 0.9rem;
		resize: vertical;
		box-sizing: border-box;
	}

	textarea:focus {
		border-color: var(--accent);
		outline: none;
	}

	.row {
		display: flex;
		align-items: center;
		gap: 8px;
		font-size: 0.9rem;
	}
</style>
