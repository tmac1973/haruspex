<script lang="ts">
	/**
	 * Deploy… in a session's header: give the project of an open session an
	 * app on App Toolchest. Its files stay as they are, and nothing is pushed:
	 * the message box then holds the request to prepare it, unsent.
	 */
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import DeployExisting from '#lib/components/code/DeployExisting.svelte';
	import DeployProgress from '#lib/components/code/DeployProgress.svelte';
	import Modal from '#lib/components/Modal.svelte';
	import { folderName } from '#lib/code/sessionList.ts';
	import type { CodeSessionView } from '#lib/code/sessionView.ts';
	import {
		appStays,
		connectProject,
		deployIsFixed,
		deployRun,
		deployUnderWay,
		FIRST_PUSH_MESSAGE,
		leaveDeploy,
		stopDeploy,
		stopLeaves,
		type ExistingPlan
	} from '#lib/stores/deploy.svelte.ts';
	import { getSettings, updateSettings } from '#lib/stores/settings.ts';
	import { errMessage } from '#lib/utils/error.ts';

	let {
		session,
		onclose
	}: {
		session: CodeSessionView;
		/** Closed; the project has an app now when `done`. */
		onclose: (done: boolean) => void;
	} = $props();

	const at = $derived({ root: session.root, wslDistro: session.wslDistro });
	const run = $derived(deployRun());
	const underWay = $derived(deployUnderWay());
	let plan = $state<ExistingPlan | null>(null);
	let target = $state<string | null>(null);
	let working = $state(false);
	let error = $state<string | null>(null);
	let asking = $state(false);

	async function connect(): Promise<void> {
		if (!plan || working) return;
		const now = plan;
		working = true;
		error = null;
		try {
			if (!(await connectProject(now, at))) return;
			if (now.kind === 'make') {
				session.addToDraft?.(FIRST_PUSH_MESSAGE);
				if (now.template !== getSettings().codeLastTemplate) {
					updateSettings({ codeLastTemplate: now.template });
				}
			}
			onclose(true);
		} catch (e) {
			error = errMessage(e);
		} finally {
			working = false;
		}
	}

	function close(): void {
		if (underWay) {
			asking = true;
			return;
		}
		void leaveDeploy();
		onclose(!!target);
	}

	function stopAndClose(): void {
		asking = false;
		void leaveDeploy();
		onclose(false);
	}
</script>

<Modal
	open
	maxWidth={460}
	title="Deploy {folderName(session.root)}"
	labelledBy="add-deploy-title"
	dismissable
	onclose={close}
>
	<!-- One size from the form to the last step. -->
	<div class="content">
		{#if underWay && run}
			<DeployProgress {run} />
		{/if}
		<!-- Hidden, not gone, while an app is made: a retry needs what it holds. -->
		<div hidden={underWay}>
			<DeployExisting
				{at}
				only
				choice="app_toolchest"
				bind:plan
				bind:target
				lastTemplate={getSettings().codeLastTemplate ?? ''}
				fixed={deployIsFixed()}
				onleave={close}
				onenter={() => void connect()}
			/>
			{#if run && !underWay}
				<div class="error" role="alert">
					{run.error ?? 'It was stopped.'}
					{run.appMade ? appStays(run.order.app) : ''}
				</div>
			{/if}
			{#if error}
				<div class="error" role="alert">{error}</div>
			{/if}
		</div>
	</div>
	<div class="actions">
		{#if underWay}
			<button class="btn" disabled={run?.state === 'stopping'} onclick={() => void stopDeploy()}>
				{run?.state === 'stopping' ? 'Stopping…' : 'Cancel'}
			</button>
		{:else}
			<button class="btn" onclick={close}>Cancel</button>
			<button
				class="btn btn-primary"
				title="No file of the project changes, and nothing is pushed."
				disabled={!plan || working}
				onclick={() => void connect()}
			>
				{run ? 'Retry' : 'Connect'}
			</button>
		{/if}
	</div>
</Modal>

<ConfirmDialog
	open={asking && underWay}
	title="Stop creating {run?.order.app}?"
	message={stopLeaves(run)}
	confirmLabel="Stop"
	cancelLabel="Keep going"
	onconfirm={stopAndClose}
	oncancel={() => (asking = false)}
/>

<style>
	.content {
		height: 14.5rem;
		margin: 0 -4px;
		padding: 0 4px;
		overflow-y: auto;
	}

	.error {
		margin-top: 10px;
		font-size: 0.82rem;
		color: var(--error-text);
		overflow-wrap: anywhere;
	}

	.actions {
		display: flex;
		justify-content: flex-end;
		gap: 8px;
		margin-top: 12px;
	}
</style>
