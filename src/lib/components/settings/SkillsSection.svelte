<script lang="ts">
	/**
	 * Settings → Skills: what skills exist, which are on, where they come
	 * from, and which repos' instructions the assistant may use.
	 *
	 * The list is read from disk every time the section opens (and after any
	 * change here), so a skill dropped into a folder shows up without a
	 * restart. Project skills aren't listed: they belong to a repo, and show
	 * up in that repo's Shell turns once it is trusted.
	 *
	 * Skills Haruspex ships sit in the user's folder like any other, labelled,
	 * with Restore to undo an edit or bring back a deleted one.
	 */
	import InstanceOnly from '#lib/components/settings/InstanceOnly.svelte';
	import { onMount } from 'svelte';
	import { rpc } from '#lib/ipc/rpc.ts';
	import { isTauriRuntime } from '#lib/ipc/transport.ts';
	import { pickFolder } from '#lib/ipc/pickFolder.svelte.ts';
	import CodeEditor from '#lib/components/CodeEditor.svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import type { ShippedSkill } from '#lib/ipc/gen/ShippedSkill.ts';
	import type { SkillSummary } from '#lib/ipc/gen/SkillSummary.ts';
	import type { SkillSource } from '#lib/ipc/gen/SkillSource.ts';
	import { listSkills, readSkill, repoLabel } from '#lib/skills/client.ts';
	import { unmetFor } from '#lib/skills/needs.ts';
	import { setRepoTrust, setRepoTrusted } from '#lib/skills/project.ts';
	import { getSettings, updateSkills, type SkillsConfig } from '#lib/stores/settings.ts';
	import { snapshot } from '#lib/utils/snapshot.ts';
	import { errMessage } from '#lib/utils/error.ts';

	const CLAUDE_SKILLS = '~/.claude/skills';

	const SOURCE_LABEL: Record<SkillSource, string> = {
		builtin: 'Built in',
		extra: 'Added folder',
		shared: '~/.agents/skills',
		user: 'Haruspex',
		project: 'Project'
	};

	let config = $state<SkillsConfig>(snapshot(getSettings().skills));
	let skills = $state<SkillSummary[]>([]);
	let shipped = $state<ShippedSkill[]>([]);
	let loadError = $state<string | null>(null);
	let viewing = $state<{ name: string; body: string } | null>(null);
	/** A browser can't open a folder on the computer Haruspex runs on. */
	const canOpenFolders = isTauriRuntime();

	async function refresh() {
		try {
			[skills, shipped] = await Promise.all([
				listSkills(null),
				rpc
					.skills_shipped()
					.then((r) => r ?? [])
					.catch(() => [])
			]);
			loadError = null;
		} catch (e) {
			loadError = errMessage(e);
		}
	}

	onMount(() => {
		void refresh();
	});

	function save(partial: Partial<SkillsConfig>) {
		updateSkills(partial);
		config = snapshot(getSettings().skills);
	}

	function setEnabled(name: string, enabled: boolean) {
		const disabled = config.disabled.filter((n) => n !== name);
		save({ disabled: enabled ? disabled : [...disabled, name] });
	}

	async function view(name: string) {
		if (viewing?.name === name) {
			viewing = null;
			return;
		}
		try {
			const doc = await readSkill(name);
			viewing = { name, body: doc.body };
		} catch (e) {
			loadError = errMessage(e);
		}
	}

	async function openFolder(path: string) {
		try {
			await rpc.folder_open({ path });
		} catch (e) {
			loadError = errMessage(e);
		}
	}

	async function openUserFolder() {
		try {
			await openFolder(await rpc.skills_user_dir());
		} catch (e) {
			loadError = errMessage(e);
		}
	}

	let pendingAction = $state<
		{ kind: 'delete'; name: string } | { kind: 'restore'; name: string } | null
	>(null);

	function remove(name: string) {
		pendingAction = { kind: 'delete', name };
	}

	async function performRemove(name: string) {
		try {
			await rpc.skill_delete_user({ name });
			save({ disabled: config.disabled.filter((n) => n !== name) });
			if (viewing?.name === name) viewing = null;
			await refresh();
		} catch (e) {
			loadError = errMessage(e);
		}
	}

	/** How a shipped skill in the user's folder stands; undefined for any other. */
	function shippedState(skill: SkillSummary) {
		if (skill.source !== 'user') return undefined;
		const state = shipped.find((s) => s.name === skill.name)?.state;
		return state === 'installed' || state === 'edited' ? state : undefined;
	}

	const deletedShipped = $derived(shipped.filter((s) => s.state === 'deleted').map((s) => s.name));

	function restore(name: string | null) {
		if (name) {
			pendingAction = { kind: 'restore', name };
			return;
		}
		void performRestore(null);
	}

	async function performRestore(name: string | null) {
		try {
			await rpc.skill_restore_shipped({ name });
			if (viewing?.name === name) viewing = null;
			await refresh();
		} catch (e) {
			loadError = errMessage(e);
		}
	}

	function confirmPendingAction() {
		const action = pendingAction;
		pendingAction = null;
		if (!action) return;
		if (action.kind === 'delete') void performRemove(action.name);
		else void performRestore(action.name);
	}

	async function addFolder(path?: string) {
		const chosen = path ?? (await pickFolder({ title: 'Add a skills folder' }));
		if (typeof chosen !== 'string' || config.extraDirs.includes(chosen)) return;
		save({ extraDirs: [...config.extraDirs, chosen] });
		await refresh();
	}

	async function removeFolder(path: string) {
		save({ extraDirs: config.extraDirs.filter((d) => d !== path) });
		await refresh();
	}

	function setTrust(root: string, trusted: boolean | null) {
		if (trusted === null) setRepoTrust(root, null);
		else setRepoTrusted(root, trusted);
		config = snapshot(getSettings().skills);
	}

	const repos = $derived(
		Object.entries(config.trustedRepos).sort(([a], [b]) => a.localeCompare(b))
	);
</script>

<section class="settings-section">
	<h2>When the model uses skills</h2>
	<select
		value={config.autonomous}
		onchange={(e) => save({ autonomous: e.currentTarget.value as SkillsConfig['autonomous'] })}
		title="Automatic lets a model larger than 9B pick skills by itself. Smaller models follow that poorly, so they don't, nor does any model in lean mode."
	>
		<option value="auto">Automatic (models over 9B)</option>
		<option value="on">Always</option>
		<option value="off">Never</option>
	</select>
	<p class="help">Lets the model see your skills and load one when a request matches.</p>
</section>

<section class="settings-section">
	<h2>Skills</h2>
	<p class="help">
		Folders with a <code>SKILL.md</code>, in the
		<span title="The Agent Skills format (agentskills.io), shared with other AI tools.">
			open format
		</span>.
	</p>
	<div class="actions">
		{#if canOpenFolders}
			<button class="btn btn-small" onclick={openUserFolder}>Open skills folder</button>
		{/if}
		<button class="btn btn-small" onclick={refresh}>Refresh</button>
		{#if deletedShipped.length > 0}
			<button
				class="btn btn-small"
				onclick={() => restore(null)}
				title="Brings back {deletedShipped.join(', ')}."
			>
				Restore deleted shipped skills
			</button>
		{/if}
	</div>
	{#if loadError}
		<p class="error-text">{loadError}</p>
	{/if}
	{#if skills.length === 0}
		<p class="hint">No skills yet.</p>
	{:else}
		<ul class="skill-list">
			{#each skills as skill (skill.source + ':' + (skill.dir ?? skill.name))}
				{@const enabled = !config.disabled.includes(skill.name)}
				{@const unmet = unmetFor(skill)}
				<li class="skill" class:muted={!!skill.error || skill.shadowed || !!unmet}>
					<div class="skill-head">
						<label class="toggle">
							<input
								type="checkbox"
								checked={enabled && !skill.error && !skill.shadowed}
								disabled={!!skill.error || skill.shadowed}
								onchange={(e) => setEnabled(skill.name, e.currentTarget.checked)}
							/>
							<span class="name">{skill.name}</span>
						</label>
						<span class="badge">{SOURCE_LABEL[skill.source]}</span>
						{#if skill.createdByModel}
							<span class="badge">Written by the model</span>
						{/if}
						{#if shippedState(skill)}
							<span class="badge" title="A newer release updates it unless you've edited it.">
								Shipped with Haruspex{shippedState(skill) === 'edited' ? ', edited' : ''}
							</span>
						{/if}
						{#if skill.shadowed}
							<span class="badge" title="Another skill with this name takes precedence.">
								Overridden
							</span>
						{/if}
						<span class="spacer"></span>
						{#if !skill.error && !skill.shadowed}
							<button class="btn btn-small" onclick={() => view(skill.name)}>
								{viewing?.name === skill.name ? 'Hide' : 'View'}
							</button>
						{/if}
						{#if skill.dir && canOpenFolders}
							<button class="btn btn-small" onclick={() => openFolder(skill.dir!)}>Folder</button>
						{/if}
						{#if shippedState(skill) === 'edited'}
							<button class="btn btn-small" onclick={() => restore(skill.name)}>Restore</button>
						{/if}
						{#if skill.source === 'user'}
							<button class="btn btn-danger btn-small" onclick={() => remove(skill.name)}>
								Delete
							</button>
						{/if}
					</div>
					{#if skill.error}
						<p class="error-text">Not usable: {skill.error}.</p>
					{:else}
						<p class="description">{skill.description}</p>
						{#if unmet}
							<p class="unmet">Not offered: {unmet}</p>
						{/if}
					{/if}
					<!-- By position: a skill may have the same warning twice. -->
					{#each skill.warnings as warning, i (i)}
						<p class="warning">{warning}</p>
					{/each}
					{#if viewing?.name === skill.name}
						<div class="viewer">
							<CodeEditor value={viewing.body} readonly label="{skill.name} instructions" />
						</div>
					{/if}
				</li>
			{/each}
		</ul>
	{/if}
</section>

<InstanceOnly>
	<section class="settings-section">
		<h2>Other skill folders</h2>
		<p class="help">Also read skills from these folders.</p>
		{#if config.extraDirs.length > 0}
			<ul class="plain-list">
				{#each config.extraDirs as dir (dir)}
					<li>
						<code>{dir}</code>
						<button class="btn btn-small" onclick={() => removeFolder(dir)}>Remove</button>
					</li>
				{/each}
			</ul>
		{/if}
		<div class="actions">
			<button class="btn btn-small" onclick={() => addFolder()}>Add folder…</button>
			{#if !config.extraDirs.includes(CLAUDE_SKILLS)}
				<button
					class="btn btn-small"
					onclick={() => addFolder(CLAUDE_SKILLS)}
					title="Skills installed for Claude Code. Some may expect Claude Code's own tools."
				>
					Add {CLAUDE_SKILLS}
				</button>
			{/if}
		</div>
	</section>
</InstanceOnly>

<section class="settings-section">
	<h2>Repos</h2>
	<p class="help">
		Whether the Shell assistant and Code sessions use a repo's own skills and AGENTS.md.
	</p>
	{#if repos.length === 0}
		<p class="hint">You'll be asked the first time a repo has any.</p>
	{:else}
		<ul class="plain-list">
			{#each repos as [root, answer] (root)}
				<li>
					<code title={answer.origin ?? undefined}>{repoLabel(root)}</code>
					<select
						value={answer.trusted ? 'use' : 'ignore'}
						onchange={(e) => setTrust(root, e.currentTarget.value === 'use')}
					>
						<option value="use">Use</option>
						<option value="ignore">Ignore</option>
					</select>
					<button
						class="btn btn-small"
						onclick={() => setTrust(root, null)}
						title="Ask again next time."
					>
						Forget
					</button>
				</li>
			{/each}
		</ul>
	{/if}
</section>

<ConfirmDialog
	open={pendingAction !== null}
	title={pendingAction?.kind === 'restore' ? 'Restore shipped skill?' : 'Delete skill?'}
	message={pendingAction?.kind === 'restore'
		? `Put "${pendingAction.name}" back as shipped? Your changes to it are lost.`
		: pendingAction
			? `Delete the "${pendingAction.name}" skill? Its folder is removed from disk.`
			: ''}
	confirmLabel={pendingAction?.kind === 'restore' ? 'Restore skill' : 'Delete skill'}
	onconfirm={confirmPendingAction}
	oncancel={() => (pendingAction = null)}
/>

<style>
	.actions {
		display: flex;
		gap: 0.5rem;
		margin: 0.5rem 0;
	}

	.skill-list,
	.plain-list {
		list-style: none;
		margin: 0.5rem 0 0;
		padding: 0;
	}

	.skill {
		padding: 0.6rem 0;
		border-top: 1px solid var(--border);
	}

	.skill.muted .name,
	.skill.muted .description,
	.unmet {
		color: var(--text-secondary);
	}

	.skill-head {
		display: flex;
		align-items: center;
		gap: 0.5rem;
		flex-wrap: wrap;
	}

	.toggle {
		display: flex;
		align-items: center;
		gap: 0.4rem;
	}

	.name {
		font-family: monospace;
		font-weight: 600;
	}

	.badge {
		padding: 1px 6px;
		border-radius: 4px;
		font-size: 0.72rem;
		background: var(--bg-secondary);
		color: var(--text-secondary);
	}

	.spacer {
		flex: 1;
	}

	.description,
	.unmet,
	.warning,
	.error-text {
		margin: 0.25rem 0 0 1.6rem;
		font-size: 0.85rem;
	}

	.warning {
		color: var(--text-secondary);
		font-size: 0.78rem;
	}

	.viewer {
		margin: 0.5rem 0 0 1.6rem;
		height: 280px;
	}

	.plain-list li {
		display: flex;
		align-items: center;
		gap: 0.5rem;
		padding: 0.3rem 0;
	}

	.plain-list code {
		flex: 1;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
</style>
