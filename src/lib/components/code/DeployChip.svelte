<script lang="ts">
	/**
	 * Where the session's project deploys, in its header: the App Toolchest app
	 * with a dot for how its preview and live site stand, a menu, and
	 * **Publish**. A project that deploys nowhere has **Deploy…** instead, once
	 * App Toolchest is connected.
	 *
	 * It looks when the session opens, after each turn, when the window gets
	 * focus or the menu opens, and every few seconds only while a push is
	 * reaching the preview.
	 */
	import { onMount, untrack } from 'svelte';
	import AddDeployDialog from '#lib/components/code/AddDeployDialog.svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import PushDialog from '#lib/components/code/PushDialog.svelte';
	import PublishDialog from '#lib/components/code/PublishDialog.svelte';
	import {
		fixPushRequest,
		fixRequest,
		publishBlocked,
		pushBlocked,
		standing,
		standingWords,
		type SessionDeploy
	} from '#lib/code/sessionDeploy.svelte.ts';
	import type { CodeSessionView } from '#lib/code/sessionView.ts';
	import type { DeployState } from '#lib/ipc/gen/DeployState.ts';
	import { deployOffered } from '#lib/stores/appToolchest.svelte.ts';
	import { registerCoreEventListener } from '#lib/stores/coreEventBridge.svelte.ts';
	import { showToast } from '#lib/stores/toasts.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';
	import { openInBrowser } from '#lib/utils/openInBrowser.ts';

	let { session, deploy }: { session: CodeSessionView; deploy: SessionDeploy } = $props();

	const FOLLOW_MS = 3000;
	/** About five minutes: a push that takes longer is stuck. */
	const FOLLOW_MOST = 100;

	const app = $derived(deploy.state);
	const now = $derived(app ? standing(app) : null);
	const blocked = $derived(app ? publishBlocked(app, session.readOnly) : null);
	const last = $derived(deploy.publishing);

	let open = $state(false);
	let root = $state<HTMLDivElement | null>(null);
	let working = $state(false);
	let checking = $state(false);
	let leaving = $state(false);
	let adding = $state(false);
	const mayAdd = $derived(!app && deploy.reads > 0 && !session.readOnly && deployOffered());
	const mayPush = $derived(!!app && (!!deploy.pushing || !pushBlocked(app, session.readOnly)));
	let pushOpen = $state(false);
	/** What the dialog shows, as it stood when it opened: that is what goes live. */
	let offered = $state.raw<DeployState | null>(null);

	// The session opened, or moved to another folder.
	$effect(() => {
		void session.root;
		void untrack(() => deploy.refresh());
	});

	// A turn ended: it may have pushed.
	let wasBusy = false;
	$effect(() => {
		const busy = session.busy;
		if (wasBusy && !busy) void untrack(() => deploy.refresh());
		wasBusy = busy;
	});

	let followed = 0;
	$effect(() => {
		void deploy.reads;
		if (now !== 'syncing') {
			followed = 0;
			return;
		}
		if (followed >= FOLLOW_MOST) return;
		followed += 1;
		const timer = setTimeout(() => void deploy.refresh(), FOLLOW_MS);
		return () => clearTimeout(timer);
	});

	onMount(() => {
		const onFocus = () => {
			if (deploy.state) void deploy.refresh();
		};
		window.addEventListener('focus', onFocus);
		// The app may have been given to someone else.
		const unlisten = registerCoreEventListener((event) => {
			if (event.type === 'accessChanged') void deploy.refresh();
		});
		return () => {
			window.removeEventListener('focus', onFocus);
			unlisten();
		};
	});

	function toggle() {
		open = !open;
		if (open) void deploy.refresh();
	}

	function visit(url: string | null) {
		open = false;
		if (url) void openInBrowser(url);
	}

	async function change(what: () => Promise<void>, failed: string) {
		if (working) return;
		open = false;
		working = true;
		try {
			await what();
		} catch (e) {
			showToast(`${failed}: ${errMessage(e)}`, { kind: 'error' });
		} finally {
			working = false;
		}
	}

	async function openPublish() {
		// One under way, or one that failed and nobody has looked at.
		if (last) {
			offered = app;
			return;
		}
		checking = true;
		await deploy.refresh();
		checking = false;
		if (!app) return;
		if (blocked) showToast(blocked);
		else offered = app;
	}

	function closePublish() {
		offered = null;
		deploy.clearPublish();
	}

	function fix() {
		if (last) session.addToDraft?.(fixRequest(last));
		closePublish();
	}

	function closePush() {
		pushOpen = false;
		deploy.clearPush();
	}

	function fixPush() {
		if (deploy.pushing) session.addToDraft?.(fixPushRequest(deploy.pushing));
		closePush();
	}

	function onWindowClick(e: MouseEvent) {
		if (open && root && !e.composedPath().includes(root)) open = false;
	}

	function onKey(e: KeyboardEvent) {
		if (open && e.key === 'Escape') open = false;
	}
</script>

<svelte:window onclick={onWindowClick} onkeydown={onKey} />

{#if app && now}
	<div class="deploy" bind:this={root}>
		<button
			class="chip"
			data-testid="deploy-chip"
			data-state={now}
			title={`${app.target.app} on App Toolchest\n${standingWords(app)}`}
			aria-haspopup="menu"
			aria-expanded={open}
			onclick={toggle}
		>
			<span class="dot {now}" aria-hidden="true"></span>
			<span class="name">{app.target.app}</span>
		</button>
		<button
			class="chip publish"
			data-testid="deploy-publish"
			disabled={checking || (!last && !!blocked)}
			title={last ? undefined : (blocked ?? 'Put the preview on the live address.')}
			onclick={() => void openPublish()}
		>
			{deploy.busy ? 'Publishing…' : last?.state === 'failed' ? 'Publish failed' : 'Publish'}
		</button>

		{#if open}
			<div class="menu" role="menu" data-testid="deploy-menu">
				<p class="label">{standingWords(app)}</p>
				{#if mayPush}
					<button
						role="menuitem"
						title="Commit the project's changes and send them to the preview."
						onclick={() => {
							open = false;
							pushOpen = true;
						}}
					>
						{deploy.pushing?.state === 'running' ? 'Pushing…' : 'Push…'}
					</button>
					<div class="sep"></div>
				{/if}
				<button
					role="menuitem"
					disabled={!app.target.previewUrl}
					onclick={() => visit(app.target.previewUrl)}
				>
					Open preview
				</button>
				<button
					role="menuitem"
					disabled={!app.target.liveUrl || (!app.live && !app.problem)}
					onclick={() => visit(app.target.liveUrl)}
				>
					Open live
				</button>
				<button role="menuitem" disabled={!app.appPage} onclick={() => visit(app.appPage)}>
					Open in App Toolchest
				</button>
				<div class="sep"></div>
				<button
					role="menuitem"
					title="Get the project a new git token. The old one stops working."
					disabled={working || app.problem === 'not_connected'}
					onclick={() => void change(deploy.reconnect, "Couldn't reconnect")}
				>
					Reconnect
				</button>
				<button
					role="menuitem"
					disabled={working || deploy.busy}
					onclick={() => {
						open = false;
						leaving = true;
					}}
				>
					Disconnect project…
				</button>
			</div>
		{/if}
	</div>

	<ConfirmDialog
		open={leaving}
		title="Disconnect this project from {app.target.app}?"
		message="The app stays in App Toolchest, and the project's files stay here."
		confirmLabel="Disconnect"
		onconfirm={() => {
			leaving = false;
			void change(deploy.disconnect, "Couldn't disconnect");
		}}
		oncancel={() => (leaving = false)}
	/>
{:else if mayAdd}
	<button
		class="chip add"
		data-testid="deploy-add"
		title="Give this project a preview and a live address on App Toolchest."
		onclick={() => (adding = true)}
	>
		Deploy…
	</button>
{/if}

{#if adding}
	<AddDeployDialog
		{session}
		onclose={(done) => {
			adding = false;
			if (done) void deploy.refresh();
		}}
	/>
{/if}

{#if pushOpen && app}
	<PushDialog {deploy} session={session.id} {app} onclose={closePush} onfix={fixPush} />
{/if}

{#if offered}
	<PublishDialog {deploy} app={offered} onclose={closePublish} onfix={fix} />
{/if}

<style>
	.deploy {
		position: relative;
		display: inline-flex;
		align-items: center;
		gap: 4px;
	}

	.chip {
		display: inline-flex;
		align-items: center;
		gap: 5px;
		padding: 2px 7px;
		font-size: 0.72rem;
		font-weight: 600;
		border: 1px solid var(--border-strong);
		border-radius: 999px;
		background: none;
		color: var(--text-secondary);
		cursor: pointer;
	}

	.chip:hover:not(:disabled) {
		background: var(--bg-secondary);
		color: var(--text-primary);
	}

	.chip:disabled {
		cursor: default;
		opacity: 0.55;
	}

	.chip.add {
		border-style: dashed;
		font-weight: 500;
	}

	.name {
		max-width: 160px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.dot {
		width: 7px;
		height: 7px;
		border-radius: 50%;
		background: var(--text-secondary);
	}

	.dot.current {
		background: var(--success, #2da44e);
	}

	.dot.ahead,
	.dot.unpublished,
	.dot.syncing {
		background: var(--warning, #d9a400);
	}

	.dot.failed {
		background: var(--error-text, #d73a49);
	}

	.dot.unreachable,
	.dot.stopped {
		opacity: 0.45;
	}

	.menu {
		position: absolute;
		top: calc(100% + 4px);
		left: 0;
		z-index: 30;
		min-width: 220px;
		max-width: 340px;
		padding: 4px;
		border: 1px solid var(--border-strong);
		border-radius: 8px;
		background: var(--bg-primary);
		box-shadow: 0 8px 24px rgba(0, 0, 0, 0.25);
	}

	.menu button {
		display: block;
		width: 100%;
		padding: 5px 8px;
		border: none;
		border-radius: 5px;
		background: none;
		color: var(--text-primary);
		font-size: 0.78rem;
		text-align: left;
		cursor: pointer;
	}

	.menu button:hover:not(:disabled) {
		background: var(--bg-secondary);
	}

	.menu button:disabled {
		cursor: default;
		opacity: 0.6;
	}

	.label {
		margin: 4px 8px;
		font-size: 0.72rem;
		color: var(--text-secondary);
	}

	.sep {
		height: 1px;
		margin: 4px 0;
		background: var(--border);
	}
</style>
