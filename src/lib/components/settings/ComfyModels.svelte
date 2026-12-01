<script lang="ts">
	import { onMount } from 'svelte';
	import { errMessage } from '#lib/utils/error.ts';
	import { formatGigabytes } from '#lib/utils/format.ts';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import Tooltip from '#lib/components/Tooltip.svelte';
	import {
		cancelDownload,
		getActiveDownload,
		runDownload,
		syncDownloads
	} from '#lib/stores/downloads.svelte.ts';
	import { getSettings } from '#lib/stores/settings.ts';
	import type { ComfyModelFile } from '#lib/ipc/gen/ComfyModelFile.ts';
	import type { ComfyModelSet } from '#lib/ipc/gen/ComfyModelSet.ts';
	import {
		chooseRoute,
		installDirect,
		installViaManager,
		managerRefusalHint,
		manualList,
		missingFiles,
		modelSets,
		type InstallFamily,
		type InstallRoute,
		type ManagerApi
	} from '#lib/image/comfyui/provision.ts';
	import { missingVideoFiles } from '#lib/videogen/comfyui/provision.ts';

	interface Props {
		/** The server, and the key to send it: the open model's. */
		baseUrl: string;
		apiKey: string;
		/** Bumped by the parent after each probe, so the rows re-check. */
		probeCount: number;
		/** Ask the parent to probe again: a new model shows up in its list. */
		onInstalled: () => void;
		/** Which models the card offers: Settings → Image generation's, or Settings → Video generation's. */
		kind?: 'image' | 'video';
	}
	let { baseUrl, apiKey, probeCount, onInstalled, kind = 'image' }: Props = $props();

	/** What `set` lacks on the server, asked the way its kind's workflows find files. */
	const missingOf = (c: { baseUrl: string; apiKey: string }, set: ComfyModelSet) =>
		set.kind === 'video' ? missingVideoFiles(c, set) : missingFiles(c, set);

	interface Row {
		set: ComfyModelSet;
		missing: ComfyModelFile[];
	}

	let rows = $state<Row[]>([]);
	let route = $state<InstallRoute | null>(null);
	let manager = $state<ManagerApi | null>(null);
	let busy = $state<string | null>(null);
	let managerStatus = $state('');
	let error = $state('');
	let pendingInstall = $state<Row | null>(null);
	/** The family whose file list was just copied, for a brief confirmation. */
	let copied = $state<string | null>(null);

	onMount(() => void syncDownloads());

	const directProgress = $derived.by(() => {
		if (!busy || route !== 'direct') return '';
		const active = getActiveDownload();
		if (!active || active.key !== `comfy:${busy}` || !active.progress) return 'Starting…';
		const p = active.progress;
		return p.total > 0
			? `${p.stage} — ${formatGigabytes(p.downloaded)} of ${formatGigabytes(p.total)}`
			: p.stage;
	});
	const status = $derived(route === 'direct' ? directProgress : managerStatus);

	const cfg = () => ({ baseUrl, apiKey });

	async function refresh() {
		error = '';
		try {
			const sets = (await modelSets()).filter((s) => s.kind === kind);
			rows = await Promise.all(
				sets.map(async (set) => ({ set, missing: await missingOf(cfg(), set) }))
			);
			({ route, manager } = await chooseRoute(cfg()));
		} catch (e) {
			rows = [];
			error = errMessage(e);
		}
	}

	$effect(() => {
		void probeCount;
		void refresh();
	});

	function total(files: ComfyModelFile[]): number {
		return files.reduce((n, f) => n + f.size_bytes, 0);
	}

	const ROLE: Record<ComfyModelFile['folder'], string> = {
		diffusion_models: 'model',
		text_encoders: 'text encoder',
		vae: 'VAE',
		loras: 'Lightning LoRA',
		upscale_models: 'upscaler',
		audio_encoders: 'audio encoder',
		checkpoints: 'model',
		latent_upscale_models: 'latent upscaler'
	};

	const ROUTE_TIP: Record<InstallRoute, string> = {
		direct:
			"Downloads into ComfyUI's own model folders on this machine, checked against the publisher's checksum.",
		manager:
			'Queued with ComfyUI-Manager on the server, which downloads the files itself. It reports no progress.',
		manual:
			'Neither this machine nor ComfyUI-Manager can place the files; copy the list and put them in place.'
	};

	function install(row: Row) {
		// Asked before anything downloads: the point is to stop gigabytes
		// arriving for a licence the user cannot use.
		if (!row.set.commercial_use) {
			pendingInstall = row;
			return;
		}
		void runInstall(row);
	}

	async function runInstall(row: Row) {
		busy = row.set.family;
		error = '';
		managerStatus = 'Starting…';
		try {
			if (route === 'direct') {
				await runDownload(`comfy:${row.set.family}`, () =>
					installDirect(cfg(), row.set.family as InstallFamily, getSettings().proxy)
				);
			} else if (route === 'manager' && manager) {
				await installViaManager(cfg(), manager, row.missing, (f) => {
					managerStatus = `ComfyUI-Manager is downloading ${f}…`;
				});
				const still = await missingOf(cfg(), row.set);
				if (still.length > 0) error = managerRefusalHint(cfg());
			}
		} catch (e) {
			error = errMessage(e);
		} finally {
			busy = null;
			managerStatus = '';
			await refresh();
			onInstalled();
		}
	}

	async function cancel() {
		await cancelDownload();
	}

	async function copy(row: Row) {
		try {
			await navigator.clipboard.writeText(manualList(row.missing));
			copied = row.set.family;
			setTimeout(() => {
				if (copied === row.set.family) copied = null;
			}, 1500);
		} catch {
			error = 'Could not copy the file list.';
		}
	}
</script>

{#if rows.length > 0}
	<section class="settings-section">
		<h2>
			Models on the server
			{#if route}<Tooltip label="How models are installed" text={ROUTE_TIP[route]} />{/if}
		</h2>
		{#each rows as row (row.set.family)}
			<div class="model">
				<div class="model-head">
					<strong>{row.set.label}</strong>
					{#if row.missing.length === 0}<span class="badge">installed</span>{/if}
				</div>
				<p class="help">
					{row.set.license}
					<a href={row.set.license_url} target="_blank" rel="noreferrer">Full text</a>
				</p>
				{#if row.missing.length > 0}
					<p
						class="help"
						title={row.missing.map((f) => `models/${f.folder}/${f.filename}`).join('\n')}
					>
						Needs its {row.missing.map((f) => ROLE[f.folder]).join(', ')} ({formatGigabytes(
							total(row.missing)
						)}).
					</p>
					<div class="actions">
						{#if route === 'manual'}
							<button onclick={() => copy(row)}>Copy file list</button>
							{#if copied === row.set.family}<span class="detail">Copied.</span>{/if}
						{:else if busy === row.set.family}
							{#if route === 'direct'}<button onclick={cancel}>Cancel</button>{/if}
						{:else}
							<button onclick={() => install(row)} disabled={busy !== null}>Install</button>
						{/if}
						{#if busy === row.set.family && status}<span class="detail">{status}</span>{/if}
					</div>
				{/if}
			</div>
		{/each}
		{#if error}<p class="warn">{error}</p>{/if}
	</section>
{/if}

<ConfirmDialog
	open={pendingInstall !== null}
	title="Non-commercial licence"
	message={pendingInstall
		? `${pendingInstall.set.license}\n\nThis model may not be used commercially. Install it anyway?`
		: ''}
	confirmLabel="Install anyway"
	destructive={false}
	onconfirm={() => {
		const row = pendingInstall;
		pendingInstall = null;
		if (row) void runInstall(row);
	}}
	oncancel={() => (pendingInstall = null)}
/>

<style>
	.actions {
		display: flex;
		align-items: center;
		gap: 10px;
		flex-wrap: wrap;
		margin-top: 6px;
	}

	.detail {
		font-size: 0.85em;
		color: var(--text-muted, #888);
	}
</style>
