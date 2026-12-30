<script lang="ts">
	/**
	 * Deploy to: nowhere, or a new app on the user's App Toolchest, with its
	 * template and name. For a new project in the New session dialog, which can
	 * be the code of an app they have instead, and within `DeployExisting` for
	 * one that is there.
	 * `order` is what to
	 * make, once all of it is known and valid.
	 *
	 * App Toolchest is asked for nothing until it is picked, so a project that
	 * deploys nowhere never waits for it.
	 */
	import { untrack, type Snippet } from 'svelte';
	import ModeSelector from '#lib/components/ModeSelector.svelte';
	import { appNameFor, appNameProblem } from '#lib/code/appName.ts';
	import type { DeployApps } from '#lib/ipc/gen/DeployApps.ts';
	import type { DeployTemplate } from '#lib/ipc/gen/DeployTemplate.ts';
	import { rpc } from '#lib/ipc/rpc.ts';
	import {
		appToolchest,
		checkAppToolchest,
		mayConnectAppToolchest,
		type AppToolchestView
	} from '#lib/stores/appToolchest.svelte.ts';
	import { openSettings } from '#lib/stores/settingsNav.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';

	export type DeployChoice = 'nowhere' | 'app_toolchest' | 'open_app';
	export interface AppOrder {
		app: string;
		template: string;
		/** The app is there: the project gets its code. */
		open?: true;
	}

	interface Props {
		/** The project's name, which the app's comes from until it is edited. */
		project: string;
		choice: DeployChoice;
		/** The template used last, offered first. */
		lastTemplate: string;
		order: AppOrder | null;
		/** The app is made already: only the same order can go on. */
		fixed: boolean;
		/** Settings opened over the dialog. */
		onleave: () => void;
		/** Enter in the name. */
		onenter: () => void;
		/** An app to open was picked. */
		onpick?: (app: string) => void;
		/** The project has code: only templates that can take it. */
		existing?: boolean;
		/** No choice to show: it is App Toolchest. */
		only?: boolean;
		/** Shown in place of the app's fields. */
		instead?: Snippet;
		/** Shown below the app's fields. */
		more?: Snippet;
	}

	let {
		project,
		choice = $bindable(),
		lastTemplate,
		order = $bindable(),
		fixed,
		onleave,
		onenter,
		onpick,
		existing = false,
		only = false,
		instead,
		more
	}: Props = $props();

	const CHOICES: { value: DeployChoice; title: string; description: string }[] = $derived([
		{ value: 'nowhere', title: 'Nowhere', description: 'The project stays in its folder.' },
		{
			value: 'app_toolchest',
			title: 'App Toolchest',
			description: existing
				? 'Gives the project a preview and a live address on your server.'
				: 'Starts from a template, with a preview and a live address on your server.'
		},
		...(existing
			? []
			: [
					{
						value: 'open_app' as const,
						title: 'Open your app',
						description: 'Open one of your apps: its code becomes the project.'
					}
				])
	]);
	const REASONS: Record<Exclude<AppToolchestView, 'ready'>, string> = {
		not_configured: "App Toolchest isn't connected.",
		offline: "App Toolchest doesn't answer.",
		certificate_changed: "App Toolchest's certificate changed.",
		sign_in: 'App Toolchest needs you to sign in.',
		too_old: 'This App Toolchest is too old.',
		cannot_create: 'Haruspex may not create apps on this App Toolchest.'
	};

	const connection = $derived(appToolchest());
	const opening = $derived(choice === 'open_app');
	const picked = $derived(choice !== 'nowhere');
	const ready = $derived(
		connection.state === 'ready' || (opening && connection.state === 'cannot_create')
	);
	/** Someone who can't set it up isn't sent to where that is done. */
	const maySetUp = $derived(mayConnectAppToolchest());

	let templates = $state<DeployTemplate[] | null>(null);
	let template = $state('');
	/** The user's apps, and how many they may have. */
	let mine = $state<DeployApps | null>(null);
	let pickedApp = $state('');
	let error = $state<string | null>(null);
	/** The name as typed; null follows the project's. */
	let typed = $state<string | null>(null);

	const app = $derived(typed ?? appNameFor(project));
	const problem = $derived(appNameProblem(app));
	const chosen = $derived(templates?.find((t) => t.id === template));
	// Nothing is wrong yet with a name nobody has begun.
	const said = $derived(app || typed !== null || project.trim() ? problem : null);

	/** They have as many apps as they may. */
	const full = $derived(!!mine && mine.limit !== null && mine.used >= mine.limit);

	$effect(() => {
		if (!picked || !ready) order = null;
		else if (opening) {
			const there = mine?.apps.includes(pickedApp);
			order = there ? { app: pickedApp, template: '', open: true } : null;
		} else order = chosen && !problem && !full ? { app, template } : null;
	});

	$effect(() => {
		if (picked) void untrack(() => checkAppToolchest());
	});

	$effect(() => {
		if (!picked || !ready) return;
		let current = true;
		error = null;
		const failed = (e: unknown) => {
			if (current) error = errMessage(e);
		};
		if (opening || !maySetUp) {
			rpc.deploy_apps().then((found) => {
				if (current) mine = found;
			}, failed);
		}
		if (opening) {
			return () => {
				current = false;
			};
		}
		rpc.deploy_templates().then((list) => {
			if (!current) return;
			templates = existing ? list.filter((t) => t.supports_empty) : list;
			const wanted = untrack(() => template) || lastTemplate;
			template = (templates.find((t) => t.id === wanted) ?? templates[0])?.id ?? '';
		}, failed);
		return () => {
			current = false;
		};
	});

	function toSettings(): void {
		onleave();
		openSettings('code', 'app-toolchest');
	}
</script>

<div class="deploy">
	{#if !only}
		<span class="label" id="deploy-to">Deploy to</span>
	{/if}
	<fieldset hidden={only} aria-labelledby="deploy-to" disabled={fixed}>
		<ModeSelector
			name="new-session-deploy"
			value={choice}
			options={CHOICES}
			onchange={(c) => (choice = c)}
		/>
	</fieldset>
	{#if picked && !ready}
		{#if connection.checking}
			<div class="reason" role="status">Looking for App Toolchest…</div>
		{:else if connection.state !== 'ready'}
			<div class="reason" role="status" title={connection.detail ?? undefined}>
				{#if maySetUp}
					{REASONS[connection.state]}
					<button type="button" class="link" onclick={toSettings}>
						Settings → Code → App Toolchest
					</button>
				{:else}
					{connection.state === 'sign_in'
						? 'App Toolchest needs an admin to sign in.'
						: REASONS[connection.state]}
					Ask an admin.
				{/if}
			</div>
		{/if}
	{:else if picked && instead}
		{@render instead()}
	{:else if picked && error}
		<div class="reason" role="alert">{error}</div>
	{:else if opening}
		{#if !mine}
			<div class="reason" role="status">Loading your apps…</div>
		{:else if mine.apps.length === 0}
			<div class="reason" role="status">You have no apps yet.</div>
		{:else}
			<div class="app-row">
				<label for="deploy-open">App</label>
				<select
					id="deploy-open"
					bind:value={pickedApp}
					disabled={fixed}
					onchange={() => onpick?.(pickedApp)}
				>
					{#if !pickedApp}<option value="">Pick an app</option>{/if}
					{#each mine.apps as name (name)}
						<option value={name}>{name}</option>
					{/each}
				</select>
			</div>
		{/if}
	{:else if picked && full && !fixed}
		<div class="reason" role="status">
			You have {mine?.used} of {mine?.limit} apps. Ask an admin for room for more.
		</div>
	{:else if picked && !templates}
		<div class="reason" role="status">Loading the templates…</div>
	{:else if picked && existing && templates?.length === 0}
		<div class="reason" role="alert">
			This App Toolchest can't take existing projects. Update it first.
		</div>
	{:else if picked && templates}
		<div class="app-row">
			{#if templates.length > 1}
				<label for="deploy-template">Template</label>
				<select id="deploy-template" bind:value={template} disabled={fixed}>
					{#each templates as t (t.id)}
						<option value={t.id}>{t.title}</option>
					{/each}
				</select>
			{:else}
				<span class="name">Template</span>
				<span>{chosen?.title ?? 'This server has none.'}</span>
			{/if}
		</div>
		{#if chosen?.description}
			<div class="reason">{chosen.description}</div>
		{/if}
		<div class="app-row">
			<label for="deploy-app">App name</label>
			<input
				id="deploy-app"
				placeholder="my-app"
				spellcheck="false"
				autocomplete="off"
				title="Part of the app's address."
				disabled={fixed}
				aria-invalid={!!said}
				aria-describedby={said ? 'deploy-app-problem' : undefined}
				value={app}
				oninput={(e) => (typed = e.currentTarget.value || null)}
				onkeydown={(e) => {
					if (e.key !== 'Enter') return;
					e.preventDefault();
					onenter();
				}}
			/>
		</div>
		{#if said}
			<div class="reason problem" id="deploy-app-problem">{said}</div>
		{/if}
		{@render more?.()}
	{/if}
</div>

<style>
	.deploy {
		margin-top: 14px;
		font-size: 0.85rem;
	}

	fieldset {
		margin: 6px 0 0;
		padding: 0;
		border: 0;
		min-width: 0;
	}

	.app-row {
		display: flex;
		align-items: center;
		gap: 8px;
		margin-top: 10px;
	}

	.app-row label,
	.app-row .name {
		flex: 0 0 5.5em;
	}

	.app-row select,
	.app-row input {
		flex: 1;
		min-width: 0;
		box-sizing: border-box;
		padding: 6px 10px;
		border: 1px solid var(--border-strong);
		border-radius: 7px;
		background: var(--bg-input);
		color: var(--text-primary);
		font-size: 0.85rem;
	}

	.reason {
		margin-top: 8px;
		font-size: 0.78rem;
		color: var(--text-secondary);
	}

	.problem {
		color: var(--error-text);
	}

	.link {
		padding: 0;
		border: 0;
		background: none;
		color: var(--accent);
		font: inherit;
		cursor: pointer;
		text-decoration: underline;
	}
</style>
