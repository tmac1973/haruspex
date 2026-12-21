<script lang="ts">
	/**
	 * Settings → General → Backups: back up now with a Back up job, into its
	 * folder, and put a whole backup back at a restart: one listed in a job's
	 * folder, or any file a Back up job or `haruspex-server backup` made. The
	 * desktop window only (`canRestoreHere`).
	 */
	import { onDestroy } from 'svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import { enqueue, getActiveRunForJob } from '#lib/agent/jobs/runner.svelte.ts';
	import {
		backupJobs,
		backupPlace,
		describeRunEnd,
		listBackups,
		restoreFromRemote,
		type BackupPlace,
		type RemotePlace
	} from '#lib/backup/jobs.ts';
	import {
		describeBackup,
		pickBackupToRestore,
		restoreAndRestart,
		type BackupSummary
	} from '#lib/backup/restore.ts';
	import { getJobRun } from '#lib/stores/jobRuns.svelte.ts';
	import { getJob, getJobs, loadJobs, type JobSummary } from '#lib/stores/jobs.svelte.ts';
	import { showToast } from '#lib/stores/toasts.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';

	/** How often a Back up now run started here is checked until it ends. */
	const RUN_POLL_MS = 1500;

	let busy = $state(false);
	let picked = $state<BackupSummary | null>(null);
	/** Where the picked backup is, when it isn't a file here. */
	let pickedFrom = $state<RemotePlace | null>(null);
	let downloading = $state(false);
	let confirming = $state(false);
	let passphrase = $state('');
	/** Each job's backups, newest first, or why they couldn't be listed. */
	let lists = $state<Record<number, BackupSummary[] | string>>({});
	/** Where each job backs up to, once its settings are read. */
	let places = $state<Record<number, BackupPlace>>({});
	/** The Back up now run started here for each job, until it ends. */
	let started = $state<Record<number, number>>({});
	const timers: Record<number, ReturnType<typeof setInterval>> = {};
	/** The jobs whose folder has been listed, or is being. */
	const listed: Record<number, true> = {};

	const jobs = $derived(backupJobs(getJobs()));

	// Fresh, so a job another client made shows.
	void loadJobs().catch(() => {});

	$effect(() => {
		for (const job of jobs) {
			if (listed[job.id]) continue;
			listed[job.id] = true;
			void refresh(job);
		}
	});

	onDestroy(() => {
		for (const t of Object.values(timers)) clearInterval(t);
	});

	async function refresh(job: JobSummary) {
		const full = await getJob(job.id);
		const place = backupPlace(full?.type_config ?? null, job.working_dir);
		places[job.id] = place;
		try {
			lists[job.id] = await listBackups(place);
		} catch (e) {
			lists[job.id] = errMessage(e);
		}
	}

	async function backUpNow(job: JobSummary) {
		const runId = await enqueue(job.id);
		if (runId === null) {
			showToast(`${job.name}: the backup didn't start.`, { kind: 'error' });
			return;
		}
		started[job.id] = runId;
		timers[job.id] = setInterval(() => void check(job, runId), RUN_POLL_MS);
	}

	async function check(job: JobSummary, runId: number) {
		const run = await getJobRun(runId);
		const said = run && describeRunEnd(run, job.name);
		// A slower check of the same run may land after the one that said it.
		if (!said || started[job.id] !== runId) return;
		clearInterval(timers[job.id]);
		delete timers[job.id];
		delete started[job.id];
		showToast(said.text, { kind: said.ok ? 'success' : 'error' });
		await refresh(job);
	}

	function running(job: JobSummary): boolean {
		return job.id in started || getActiveRunForJob(job.id) !== null;
	}

	function pick(backup: BackupSummary, place: BackupPlace | null = null) {
		picked = backup;
		pickedFrom = place && place.kind !== 'folder' ? place : null;
		passphrase = '';
	}

	async function choose() {
		busy = true;
		try {
			const backup = await pickBackupToRestore();
			if (backup) pick(backup);
		} catch (e) {
			showToast(errMessage(e), { kind: 'error' });
		} finally {
			busy = false;
		}
	}

	async function restore() {
		if (!picked) return;
		confirming = false;
		busy = true;
		try {
			if (pickedFrom) {
				downloading = true;
				await restoreFromRemote(pickedFrom, picked, passphrase);
			} else {
				await restoreAndRestart(picked, passphrase);
			}
		} catch (e) {
			showToast(`The restore didn't start: ${errMessage(e)}`, { kind: 'error' });
			busy = false;
			downloading = false;
		}
	}

	function fileName(path: string): string {
		return path.split(/[\\/]/).pop() ?? path;
	}
</script>

<section class="settings-section">
	<h2>Backups</h2>
	<p class="lede">Back up now with a Back up job, or put a whole backup back.</p>
	{#each jobs as job (job.id)}
		{@const list = lists[job.id]}
		{@const place = places[job.id]}
		{@const where = place && place.kind !== 'folder' ? place.label : job.working_dir}
		<div class="job">
			<div class="job-head">
				<div class="job-name">
					<strong>{job.name}</strong>
					<span class="folder" title={where}>{where}</span>
				</div>
				<button
					class="btn"
					onclick={() => void backUpNow(job)}
					disabled={busy || running(job)}
					title="Runs this job now. Jobs shows its progress."
				>
					{running(job) ? 'Backing up…' : 'Back up now'}
				</button>
			</div>
			{#if typeof list === 'string'}
				<p class="hint error">{list}</p>
			{:else if list && list.length > 0}
				<ul class="backups">
					{#each list as backup (backup.file)}
						<li class:picked={picked?.file === backup.file}>
							<span title={backup.file}>{describeBackup(backup)}</span>
							<button
								class="btn btn-small"
								onclick={() => pick(backup, place ?? null)}
								disabled={busy}
								title={fileName(backup.file)}
							>
								Restore…
							</button>
						</li>
					{/each}
				</ul>
			{:else if list}
				<p class="hint">No backups in this folder yet.</p>
			{/if}
		</div>
	{/each}
	<button
		class="btn"
		onclick={() => void choose()}
		disabled={busy}
		title="A backup a Back up job or haruspex-server backup made. Haruspex restarts to restore it."
	>
		{jobs.length > 0 ? 'Restore another file…' : 'Restore…'}
	</button>
	{#if picked}
		<div class="restore">
			<p>{describeBackup(picked)}</p>
			{#if picked.secrets || picked.encrypted}
				<label class="pass">
					<span>Passphrase</span>
					<input
						type="password"
						autocomplete="off"
						bind:value={passphrase}
						aria-label="Backup passphrase"
						title={picked.encrypted
							? 'The backup is encrypted: it needs its passphrase. Its saved secrets come back too.'
							: 'Restores its saved secrets too. Leave it empty to keep the ones here.'}
					/>
				</label>
			{/if}
			<div class="actions">
				<button
					class="btn btn-danger"
					onclick={() => (confirming = true)}
					disabled={busy || (picked.encrypted && !passphrase)}
					title={pickedFrom ? `Downloads it from ${pickedFrom.label} first.` : undefined}
				>
					{downloading ? 'Downloading…' : 'Restore and restart'}
				</button>
				<button class="btn" onclick={() => (picked = null)} disabled={busy}>Cancel</button>
			</div>
		</div>
	{/if}
</section>

<ConfirmDialog
	open={confirming}
	title="Restore this backup?"
	message="Haruspex restarts and replaces your conversations, notebooks, jobs and settings with the backup's. What is here now is moved to a restore-previous folder in Haruspex's data folder."
	confirmLabel="Restore and restart"
	onconfirm={() => void restore()}
	oncancel={() => (confirming = false)}
/>

<style>
	.lede {
		margin: 0 0 10px;
		color: var(--text-secondary);
		font-size: 0.9rem;
	}

	.job {
		margin: 0 0 12px;
		padding: 10px 12px;
		border: 1px solid var(--border);
		border-radius: 8px;
	}

	.job-head {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 10px;
	}

	.job-name {
		display: flex;
		flex-direction: column;
		min-width: 0;
		font-size: 0.9rem;
	}

	.folder {
		color: var(--text-secondary);
		font-size: 0.8rem;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.backups {
		list-style: none;
		margin: 8px 0 0;
		padding: 0;
		max-height: 220px;
		overflow-y: auto;
	}

	.backups li {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
		padding: 4px 6px;
		border-radius: 6px;
		font-size: 0.85rem;
	}

	.backups li.picked {
		background: var(--bg-hover, rgba(127, 127, 127, 0.12));
	}

	.hint {
		margin: 8px 0 0;
		color: var(--text-secondary);
		font-size: 0.85rem;
	}

	.hint.error {
		color: var(--danger, #c0392b);
	}

	.actions {
		display: flex;
		gap: 8px;
		flex-wrap: wrap;
	}

	.restore {
		margin-top: 12px;
		padding: 10px 12px;
		border: 1px solid var(--border);
		border-radius: 8px;
	}

	.restore p {
		margin: 0 0 10px;
		font-size: 0.9rem;
	}

	.pass {
		display: flex;
		align-items: center;
		gap: 8px;
		margin: 0 0 10px;
		font-size: 0.9rem;
	}

	.pass input {
		flex: 1;
		max-width: 260px;
	}
</style>
