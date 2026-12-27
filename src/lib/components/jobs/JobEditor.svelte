<script lang="ts">
	import { tick, untrack } from 'svelte';
	import { pickFolder } from '#lib/ipc/pickFolder.svelte.ts';
	import JobModelFields from '#lib/components/jobs/JobModelFields.svelte';
	import {
		emptyModelForm,
		modelColumnsFromForm,
		modelFormFromColumns,
		modelFormSummary,
		modelAdvancedOf,
		writeBackModelForm,
		writeBackModelForms,
		type JobModelForm
	} from '#lib/agent/jobs/jobModelForm.ts';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import JobScheduleField from '#lib/components/jobs/JobScheduleField.svelte';
	import {
		createJob,
		updateJob,
		deleteJob,
		duplicateJob,
		getJobs,
		getJob,
		replaceJobSteps,
		scheduleToConfigJson,
		configJsonToSchedule,
		scheduleLabel,
		computeNextDueAt,
		type Schedule,
		type JobInput,
		type JobStepInput,
		type JobType
	} from '#lib/stores/jobs.svelte.ts';
	import { getActiveRunForJob } from '#lib/agent/jobs/runner.svelte.ts';
	import {
		ensureTypeAvailabilityLoaded,
		getJobType,
		isJobTypeAvailable,
		listJobTypes
	} from '#lib/agent/jobs/types/index.ts';
	import type { JobDraft } from '#lib/stores/jobsTabSelection.svelte.ts';
	import { writeDraftSpec } from '#lib/agent/jobs/draftSpec.ts';
	import { keepRunWritten } from '#lib/agent/jobs/notebookOutput.ts';

	// Platform-gated types (autonomous coding) hide from the picker until
	// their probe says otherwise; idempotent, so fire per mount.
	void ensureTypeAvailabilityLoaded();

	interface Props {
		jobId: number | 'new';
		/** What a new job starts from (a Home card's Plan this issue); unsaved until Save. */
		draft?: JobDraft | null;
		onsaved: (id: number) => void;
		ondeleted: () => void;
		oncancel: () => void;
		/** A copy of this job was created; the tab selects it. */
		onduplicated: (id: number) => void;
	}

	const { jobId, draft = null, onsaved, ondeleted, oncancel, onduplicated }: Props = $props();

	let name = $state('');
	let description = $state('');
	let workingDir = $state('');
	let schedule = $state<Schedule>({ kind: 'manual' });
	let steps = $state<JobStepInput[]>([{ prompt: '', deep_research: false }]);
	let jobType = $state<JobType>('research');
	// The selected type's editor state, owned by its JobTypeDefinition
	// (configDefaults / configFromJob / configToJson). Its Editor component
	// mutates it in place; switching types stashes it so toggling back keeps
	// unsaved edits.
	let typeConfig = $state<Record<string, unknown>>({});
	let typeConfigStash: Partial<Record<JobType, Record<string, unknown>>> = {};
	/** A proposed job's spec, written on its first save while the type is still the draft's. */
	let draftSpec = $state.raw<{ jobType: JobType; text: string } | null>(null);

	const typeDef = $derived(getJobType(jobType)!);
	const TypeEditor = $derived(typeDef.Editor);

	function setJobType(next: JobType) {
		if (next === jobType) return;
		typeConfigStash[jobType] = typeConfig;
		jobType = next;
		typeConfig = typeConfigStash[next] ?? getJobType(next)!.configDefaults();
		// An interactive type can't run unattended, so it can't carry a
		// schedule across a type switch either.
		if (getJobType(next)?.supportsSchedule === false) schedule = { kind: 'manual' };
	}

	/**
	 * Whether this type's runs can fire unattended. Interactive types (guided
	 * planning, autonomous coding) open with an interview, so a scheduled fire
	 * would park on a question modal with nobody there — the field is hidden
	 * rather than disabled, since a schedule is not a thing they can have.
	 */
	const schedulable = $derived(typeDef.supportsSchedule !== false);
	// Where this job's model calls go, and how it behaves (any job type).
	// JobModelFields owns the fields; this is their saved state.
	let modelForm = $state<JobModelForm>(emptyModelForm());
	// Bumped per load, so the model fields remount and drop the previous
	// job's probe results.
	let modelFormVersion = $state(0);
	let loading = $state(false);
	let saving = $state(false);
	let error = $state<string | null>(null);

	/**
	 * Unsaved-changes tracking.
	 *
	 * Everything the form can persist, as one comparable string. Clicking a
	 * job's run arrow used to enqueue the STORED job while the editor held
	 * newer values, so a run silently executed the version the user thought
	 * they had just changed — the parent asks this before running or
	 * switching away.
	 *
	 * Signature-of-the-whole-form rather than per-field flags: a field added
	 * to the editor later is covered automatically, where a flag would have
	 * to be remembered.
	 */
	function formSignature(): string {
		return JSON.stringify({
			name,
			description,
			workingDir,
			schedule,
			steps: $state.snapshot(steps),
			jobType,
			typeConfig: $state.snapshot(typeConfig),
			model: modelColumnsFromForm(modelForm),
			// The columns above serialise `model_advanced`; the raw advanced
			// shape also catches a change serialisation would normalise away.
			advanced: modelAdvancedOf(modelForm)
		});
	}

	/** The form as loaded (or last saved). null until the first load settles. */
	let baseline = $state<string | null>(null);

	const dirty = $derived(baseline !== null && !loading && formSignature() !== baseline);

	/** Read by the Jobs tab before it runs this job or navigates away. */
	export function hasUnsavedChanges(): boolean {
		return dirty;
	}

	/**
	 * A drafted job as it was handed over, before anyone touched it. Such a
	 * draft is still unsaved, but a newer draft can replace it without
	 * asking: it is the same unsaved proposal, only newer.
	 */
	let draftOpenedAs = $state<string | null>(null);

	/** Read by the Jobs tab when another draft arrives. */
	export function isUntouchedDraft(): boolean {
		return draftOpenedAs !== null && !loading && formSignature() === draftOpenedAs;
	}

	/**
	 * The job was renamed from its row in the list. Take the name, and count
	 * it as saved: other unsaved edits stay unsaved.
	 */
	export function takeName(saved: string): void {
		name = saved;
		if (baseline) baseline = JSON.stringify({ ...JSON.parse(baseline), name: saved });
	}

	/** Save on the parent's behalf. False when validation rejected the form. */
	export async function saveNow(): Promise<boolean> {
		return save();
	}

	/**
	 * Snapshot the loaded form as the comparison point. Deferred by a tick so
	 * a type editor's own mount effects settle first — guided planning
	 * derives its output folder from the job name on mount, which would
	 * otherwise register as an edit the user never made.
	 */
	/** A run may have written to the job since this editor loaded it; keep that. */
	async function withRunWritten(id: number, typeConfig: string | null): Promise<string | null> {
		const stored = await getJob(id);
		return keepRunWritten(typeConfig, stored?.type_config ?? null);
	}

	async function captureBaseline() {
		await tick();
		baseline = formSignature();
	}

	// Tracks jobId only. Loading reads state as well as writing it (the model
	// fields' remount counter), and a load that tracked what it reads would
	// re-run itself forever.
	$effect(() => {
		const id = jobId;
		void untrack(() => loadIntoForm(id));
	});

	async function loadIntoForm(id: number | 'new') {
		error = null;
		attempted = false;
		draftOpenedAs = null;
		// A new job starts at its type and name; a saved one at what it does.
		openSection = id === 'new' ? 'basics' : 'type';
		if (id === 'new') {
			name = '';
			description = '';
			workingDir = '';
			schedule = { kind: 'manual' };
			steps = [{ prompt: '', deep_research: false }];
			jobType = 'research';
			typeConfigStash = {};
			typeConfig = getJobType('research')!.configDefaults();
			modelForm = emptyModelForm();
			modelFormVersion++;
			draftSpec = null;
			const from = untrack(() => draft);
			if (from) {
				name = from.name;
				description = from.description ?? '';
				workingDir = from.workingDir;
				if (from.steps?.length) steps = from.steps.map((s) => ({ ...s }));
				draftSpec = from.spec ? { jobType: from.jobType, text: from.spec } : null;
				jobType = from.jobType;
				typeConfig = { ...getJobType(from.jobType)!.configDefaults(), ...from.config };
				openSection = 'type';
				// Nothing is saved yet: leaving asks first, as for any unsaved edit.
				baseline = '';
				// After a tick, like captureBaseline: a type editor's mount
				// effects are not the user's edits.
				void tick().then(() => {
					draftOpenedAs = formSignature();
				});
				return;
			}
			void captureBaseline();
			return;
		}
		loading = true;
		baseline = null;
		draftSpec = null;
		try {
			const job = await getJob(id);
			if (!job) {
				error = 'Could not load job';
				return;
			}
			name = job.name;
			description = job.description ?? '';
			workingDir = job.working_dir;
			schedule = configJsonToSchedule(job.schedule_kind, job.schedule_config) ?? {
				kind: 'manual'
			};
			steps =
				job.steps.length > 0
					? job.steps.map((s) => ({ prompt: s.prompt, deep_research: s.deep_research }))
					: [{ prompt: '', deep_research: false }];
			jobType = job.job_type;
			typeConfigStash = {};
			typeConfig =
				getJobType(job.job_type)?.configFromJob(job.type_config) ?? ({} as Record<string, unknown>);
			modelForm = modelFormFromColumns(job);
			modelFormVersion++;
		} finally {
			loading = false;
		}
		void captureBaseline();
	}

	async function pickWorkingDir() {
		try {
			const selected = await pickFolder({
				title: 'Select working directory for this job',
				defaultPath: workingDir.trim() || undefined
			});
			if (typeof selected === 'string') {
				workingDir = selected;
			}
		} catch (e) {
			console.error('Failed to pick directory:', e);
		}
	}

	function validate(): string | null {
		if (!name.trim()) return 'Name is required.';
		return (
			typeDef.validate?.({
				jobId: jobId === 'new' ? undefined : jobId,
				name,
				workingDir,
				steps: $state.snapshot(steps),
				config: $state.snapshot(typeConfig)
			}) ?? null
		);
	}

	/** Default step persistence: prompts trimmed, empties dropped. */
	function defaultPersistSteps(all: JobStepInput[]): JobStepInput[] {
		return all
			.map((s) => ({ prompt: s.prompt.trim(), deep_research: s.deep_research }))
			.filter((s) => s.prompt.length > 0);
	}

	/**
	 * A proposed job's spec, written before the job is created so a job is
	 * never saved without the spec it reads. Null when done or there is none.
	 */
	async function writeProposedSpec(dir: string): Promise<string | null> {
		const path = proposedSpecPath;
		return draftSpec && path ? writeDraftSpec(dir, path, draftSpec.text) : null;
	}

	/** Where Save writes the proposed spec, while the job is still the draft's type. */
	const proposedSpecPath = $derived(
		jobId === 'new' && draftSpec?.jobType === jobType
			? typeDef.propose?.spec?.path(typeConfig)
			: undefined
	);

	/** True when the job (and its steps) reached the DB. */
	async function save(): Promise<boolean> {
		const v = validate();
		if (v) {
			error = v;
			// Turn the amber markers red and open the section to fix first:
			// the first with an empty required field, else the type's own,
			// where every other check lives.
			attempted = true;
			openSection =
				(['basics', 'where', 'type'] as const).find((id) => missing[id].length > 0) ?? 'type';
			await tick();
			scrollEl?.querySelector<HTMLElement>(':is(input, textarea):required:invalid')?.focus();
			return false;
		}
		error = null;
		attempted = false;
		saving = true;
		try {
			// A key, size or vision typed for a remote server is saved on that
			// server, and the job (and each stage) stores a blank to follow it.
			modelForm = writeBackModelForm($state.snapshot(modelForm));
			typeConfig = writeBackModelForms($state.snapshot(typeConfig));
			// `prevDue = null` on save means anchor the interval cadence on
			// "now" rather than carrying over the previous due time. Editing
			// a schedule is treated as a reset, which matches the user's
			// mental model — "every 30 minutes starting now" rather than
			// "the next fire was scheduled at X, keep that".
			const input: JobInput = {
				name: name.trim(),
				description: description.trim() ? description.trim() : null,
				working_dir: workingDir.trim(),
				// Jobs always run unattended, so tool calls are auto-approved.
				auto_approve_tools: true,
				job_type: jobType,
				// Belt and braces: the field is hidden for interactive types, but a
				// job saved before this gate existed can still be carrying one.
				schedule_kind: schedulable ? schedule.kind : 'manual',
				schedule_config: schedulable ? scheduleToConfigJson(schedule) : null,
				next_due_at: schedulable ? computeNextDueAt(schedule, null) : null,
				// The type's own knobs, serialized by its definition — Rust
				// stores this verbatim.
				type_config: typeDef.configToJson($state.snapshot(typeConfig)),
				// The model columns: remote ones only for a specific source with
				// a URL; `model_advanced` either way. See jobModelForm.
				...modelColumnsFromForm($state.snapshot(modelForm))
			};
			const stepsToSave: JobStepInput[] = (typeDef.persistSteps ?? defaultPersistSteps)(
				$state.snapshot(steps)
			);

			let id: number;
			if (jobId === 'new') {
				const specProblem = await writeProposedSpec(input.working_dir);
				if (specProblem) {
					error = specProblem;
					return false;
				}
				const created = await createJob(input);
				if (created === null) {
					error = 'Failed to create job.';
					return false;
				}
				id = created;
			} else {
				input.type_config = await withRunWritten(jobId, input.type_config);
				const ok = await updateJob(jobId, input);
				if (!ok) {
					error = 'Failed to save job.';
					return false;
				}
				id = jobId;
			}

			const stepsOk = await replaceJobSteps(id, stepsToSave);
			if (!stepsOk) {
				error = 'Saved job but failed to save steps.';
				return false;
			}
			// Re-baseline before handing control back: `onsaved` may leave this
			// editor mounted (an existing job keeps its id), and a form that
			// still compares dirty against the pre-save values would prompt to
			// save changes that are already on disk.
			baseline = formSignature();
			onsaved(id);
			return true;
		} finally {
			saving = false;
		}
	}

	// Collapsible editor sections, one open at a time: with several open the
	// cards ran together into one long page. Each folds to a one-line
	// summary. Local UI state only — nothing here persists.
	type SectionId = 'basics' | 'where' | 'model' | 'type';
	let openSection = $state<SectionId | null>('basics');

	function toggleSection(id: SectionId) {
		openSection = openSection === id ? null : id;
	}

	/** A save was refused; the required-field markers turn from amber to red. */
	let attempted = $state(false);
	let scrollEl = $state<HTMLDivElement | undefined>();

	/** Whether this job's settings use the folder; a backup to a remote target doesn't. */
	const usesWorkingDir = $derived(typeDef.usesWorkingDir?.(typeConfig) ?? true);
	/** Each section's required fields that are still empty, by label. */
	const missing = $derived<Record<SectionId, string[]>>({
		basics: name.trim() ? [] : ['Name'],
		where:
			typeDef.workingDirPlaceholder && usesWorkingDir && !workingDir.trim()
				? [typeDef.workingDirLabel?.label ?? 'Working directory']
				: [],
		model: [],
		type: typeDef.missingRequired?.({ name, workingDir, steps, config: typeConfig }) ?? []
	});

	// Section title for the type-specific group (mock: "Steps", "Audit
	// setup", …). Falls back to the type's label for future job types.
	const typeSectionTitles: Partial<Record<JobType, string>> = {
		research: 'Steps',
		email_digest: 'Email digest',
		news_digest: 'News digest',
		audit: 'Audit setup',
		guided_planning: 'Guided planning',
		autonomous_coding: 'Autonomous coding'
	};
	const typeSectionTitle = $derived(typeSectionTitles[jobType] ?? typeDef.label);

	const basicsSummary = $derived(`${name.trim() || 'Untitled'} · ${typeDef.label}`);
	const whereSummary = $derived(
		[
			...(usesWorkingDir
				? [
						workingDir.trim()
							? (workingDir.trim().split('/').filter(Boolean).pop() ?? workingDir.trim())
							: 'No folder'
					]
				: []),
			...(schedulable ? [scheduleLabel(schedule)] : [])
		].join(' · ')
	);
	const modelSummary = $derived(modelFormSummary(modelForm));
	const typeSummary = $derived(
		jobType === 'research' ? `${steps.length} step${steps.length === 1 ? '' : 's'}` : ''
	);

	/** This job has a run going. It already ran from a snapshot taken at enqueue. */
	const isRunning = $derived(jobId !== 'new' && getActiveRunForJob(jobId)?.status === 'running');

	// Job delete awaits ConfirmDialog approval.
	let confirmingDelete = $state(false);
	/** Jobs this one's runs started; deleting it moves them to the top level. */
	const startedCount = $derived(
		typeof jobId === 'number' ? getJobs().filter((j) => j.parent_job_id === jobId).length : 0
	);

	async function deleteJobConfirmed() {
		confirmingDelete = false;
		if (jobId === 'new') return;
		saving = true;
		try {
			const deleted = await deleteJob(jobId);
			if (deleted) ondeleted();
			else error = 'Failed to delete job.';
		} finally {
			saving = false;
		}
	}

	async function duplicate() {
		if (jobId === 'new') return;
		saving = true;
		try {
			const id = await duplicateJob(jobId);
			if (id !== null) onduplicated(id);
			else error = 'Failed to duplicate job.';
		} finally {
			saving = false;
		}
	}
</script>

{#snippet collapseHead(id: SectionId, title: string, summary: string, pill: boolean = false)}
	<button
		type="button"
		class="collapse-head"
		aria-expanded={openSection === id}
		onclick={() => toggleSection(id)}
	>
		<svg
			class="chevron"
			class:open={openSection === id}
			width="12"
			height="12"
			viewBox="0 0 24 24"
			fill="none"
			stroke="currentColor"
			stroke-width="3"
			stroke-linecap="round"
			stroke-linejoin="round"
			aria-hidden="true"
		>
			<polyline points="6 9 12 15 18 9"></polyline>
		</svg>
		<span class="collapse-title">{title}</span>
		<span class="spacer"></span>
		{#if missing[id].length > 0}
			<span class="required-badge" class:refused={attempted} title={missing[id].join(', ')}>
				{missing[id].length}
				{attempted ? 'missing' : 'required'}
			</span>
		{/if}
		{#if openSection !== id && summary}
			<span class="collapse-summary" class:pill>{summary}</span>
		{/if}
	</button>
{/snippet}

<div class="job-editor" class:attempted>
	{#if loading}
		<p class="hint">Loading…</p>
	{:else}
		<div class="editor-scroll thin-scroll" bind:this={scrollEl}>
			<h3>{jobId === 'new' ? 'New job' : 'Edit job'}</h3>

			<section class="collapse">
				{@render collapseHead('basics', 'Basics', basicsSummary)}
				{#if openSection === 'basics'}
					<div class="collapse-body">
						<!-- A dropdown, not radio cards: the registry keeps growing job types
						     and the picker's screen cost must not grow with it. The selected
						     type's description renders as the hint below.

						     Locked after first save: type_config is one JSON column, so saving
						     under a different type would overwrite the old type's config
						     irrecoverably (and orphan the run history's semantics). Create a
						     new job to use a different type. -->
						<label
							class="field"
							title={jobId !== 'new'
								? 'The job type is fixed after creation — create a new job to use a different type.'
								: undefined}
						>
							<span class="label">Job type</span>
							<select
								class="type-select"
								value={jobType}
								disabled={jobId !== 'new'}
								onchange={(e) => setJobType(e.currentTarget.value as JobType)}
							>
								{#each listJobTypes().filter((d) => isJobTypeAvailable(d.id) || d.id === jobType) as d (d.id)}
									<option value={d.id}>{d.label}</option>
								{/each}
							</select>
							<span class="hint">
								{typeDef.description}
								{#if jobId !== 'new'}(Type is fixed after creation.){/if}
							</span>
						</label>

						<label
							class="field"
							title="User-visible label shown in the job list. No effect on what the model sees."
						>
							<span class="label">Name <span class="required">(required)</span></span>
							<input type="text" bind:value={name} required placeholder="Morning headlines" />
						</label>

						<label
							class="field"
							title="Optional note for yourself — not sent to the model. Use it to remember the why behind the job."
						>
							<span class="label">Description</span>
							<input type="text" bind:value={description} placeholder="Optional" />
						</label>
					</div>
				{/if}
			</section>

			<section class="collapse">
				{@render collapseHead('where', 'Where & when', whereSummary)}
				{#if openSection === 'where'}
					<div class="collapse-body">
						{#if usesWorkingDir}
							<div
								class="field"
								title={typeDef.workingDirLabel?.title ??
									(typeDef.workingDirPlaceholder
										? 'Required. Absolute path to the project this job reads and greps. Every run operates inside it.'
										: "Optional. Absolute path to a folder this job operates in. When set, every step sees it as the agent's working directory — file reads, writes, Python sandbox cwd. Leave blank for jobs that don't touch the filesystem (research, summarization, etc.) — the model just won't have fs_* tools available.")}
							>
								<span class="label">
									{typeDef.workingDirLabel?.label ?? 'Working directory'}
									{#if typeDef.workingDirPlaceholder}<span class="required">
											(required)
										</span>{:else}<span class="optional">(optional)</span>{/if}
								</span>
								<div class="workdir-row">
									<input
										type="text"
										bind:value={workingDir}
										required={!!typeDef.workingDirPlaceholder}
										placeholder={typeDef.workingDirPlaceholder ??
											"Leave blank if the job doesn't touch files"}
										class="workdir-input"
									/>
									<button
										type="button"
										class="btn"
										onclick={pickWorkingDir}
										title="Pick a folder using the system file dialog"
									>
										Browse…
									</button>
								</div>
							</div>
						{/if}

						{#if schedulable}
							<div class="field">
								<JobScheduleField {schedule} onchange={(s) => (schedule = s)} />
							</div>
						{:else}
							<p class="hint">
								{typeDef.label} runs start by interviewing you, so they only run when you start them.
							</p>
						{/if}
					</div>
				{/if}
			</section>

			{#if typeDef.usesModel !== false}
				<section class="collapse">
					{@render collapseHead('model', 'Model', modelSummary, true)}
					{#if openSection === 'model'}
						<div class="collapse-body">
							<div class="field">
								{#key modelFormVersion}
									<JobModelFields bind:form={modelForm} name="job-model-source" />
								{/key}
							</div>
						</div>
					{/if}
				</section>
			{/if}

			<!-- The selected type's own form section. Every editor gets the same
			     props (JobTypeEditorProps) and declares the subset it uses; the
			     key remounts it whenever the config object identity changes
			     (load, type switch), so mount-time initialization stays safe.
			     Folding the section unmounts the editor, but its state lives in
			     the bound typeConfig/steps, so nothing is lost. -->
			<section class="collapse">
				{@render collapseHead('type', typeSectionTitle, typeSummary)}
				{#if openSection === 'type'}
					<div class="collapse-body">
						{#key `${jobId}:${jobType}`}
							<TypeEditor
								bind:config={typeConfig}
								bind:steps
								jobName={name}
								{workingDir}
								{jobId}
								jobModel={modelForm}
							/>
						{/key}
					</div>
				{/if}
			</section>
		</div>

		{#if isRunning}
			<p class="running-note">This job is running. Changes apply to its next run.</p>
		{/if}
		{#if proposedSpecPath}
			<p class="running-note" title="The spec the chat wrote for this job.">
				Save also writes the spec to {proposedSpecPath}.
			</p>
		{/if}
		{#if error}
			<div class="error-box editor-error">{error}</div>
		{/if}

		<div class="actions">
			<div class="actions-left">
				{#if jobId !== 'new'}
					<button
						type="button"
						class="btn btn-danger"
						onclick={() => (confirmingDelete = true)}
						disabled={saving || isRunning}
						title={isRunning
							? 'Cancel or finish its run first'
							: 'Delete this job and its entire run history. Cannot be undone.'}
					>
						Delete
					</button>
					<button
						type="button"
						class="btn"
						onclick={() => void duplicate()}
						disabled={saving || dirty}
						title={dirty
							? 'Save or cancel your changes first'
							: 'Create a copy of this job, without its run history'}
					>
						Duplicate
					</button>
				{/if}
			</div>
			<div class="actions-right">
				<button
					type="button"
					class="btn"
					onclick={oncancel}
					disabled={saving}
					title="Discard unsaved changes and return to the job list"
				>
					Cancel
				</button>
				<button
					type="button"
					class="btn btn-primary"
					onclick={() => void save()}
					disabled={saving}
					title="Save the job. Use the Run button in the job list to execute it manually."
				>
					{saving ? 'Saving…' : 'Save'}
				</button>
			</div>
		</div>
	{/if}
</div>

<ConfirmDialog
	open={confirmingDelete}
	title="Delete job?"
	message={`Delete job "${name}"? This cannot be undone.` +
		(startedCount > 0
			? ` The ${startedCount === 1 ? 'job' : `${startedCount} jobs`} it started will stay.`
			: '')}
	confirmLabel="Delete job"
	onconfirm={deleteJobConfirmed}
	oncancel={() => (confirmingDelete = false)}
/>

<style>
	/* The editor is a flex column: the sections scroll, the action footer
	   stays docked at the bottom. */
	.job-editor {
		flex: 1;
		min-width: 0;
		display: flex;
		flex-direction: column;
		overflow: hidden;
	}

	.editor-scroll {
		flex: 1;
		min-height: 0;
		overflow-y: auto;
		padding: 16px 20px 8px;
	}

	h3 {
		margin: 0 0 12px 0;
		font-size: 1rem;
		font-weight: 600;
	}

	/* Collapsible section shell + header. */
	/* Not overflow: hidden. That clipped every dropdown inside a card (the
	   OpenRouter model list showed two rows); the header rounds its own
	   corners instead. */
	/* Surfaces mixed from the theme's tokens rather than new ones: in dark
	   mode --bg-secondary is barely apart from the page, so a header on it
	   and a body on the page read as one flat block. */
	.collapse {
		border: 1px solid color-mix(in srgb, var(--border) 50%, var(--border-strong));
		border-radius: 11px;
		margin-bottom: 14px;
		background: color-mix(in srgb, var(--bg-secondary) 60%, var(--bg-primary));
	}

	.collapse-head {
		width: 100%;
		min-height: 46px;
		display: flex;
		align-items: center;
		gap: 10px;
		padding: 12px 15px;
		background: color-mix(in srgb, var(--bg-secondary), var(--text-primary) 5%);
		border: none;
		border-radius: 10px;
		cursor: pointer;
		color: var(--text-primary);
		text-align: left;
	}

	.collapse-head[aria-expanded='true'] {
		border-radius: 10px 10px 0 0;
		box-shadow: inset 3px 0 0 var(--accent);
	}

	.spacer {
		flex: 1 1 0;
	}

	/* Amber before anyone presses Save, red once a save is refused. */
	.required-badge {
		flex: none;
		display: inline-flex;
		align-items: center;
		gap: 6px;
		padding: 1px 9px;
		border: 1px solid var(--warning);
		border-radius: 999px;
		font-size: 0.72rem;
		font-weight: 600;
		color: color-mix(in srgb, var(--warning) 75%, var(--text-primary));
	}

	.required-badge::before {
		content: '';
		width: 6px;
		height: 6px;
		border-radius: 50%;
		background: currentColor;
	}

	.required-badge.refused {
		border-color: var(--error-text);
		color: var(--error-text);
	}

	/* Every editor's required inputs, the type sections' included: `required`
	   on an empty input matches :invalid, so no editor has to track it. */
	.job-editor :global(:is(input, textarea):required:invalid) {
		border-color: var(--warning);
	}

	.job-editor.attempted :global(:is(input, textarea):required:invalid) {
		border-color: var(--error-text);
		box-shadow: 0 0 0 1px var(--error-text);
	}

	.chevron {
		flex: none;
		color: var(--text-muted);
		transform: rotate(-90deg);
		transition: transform 0.15s;
	}

	.chevron.open {
		color: var(--accent);
		transform: rotate(0deg);
	}

	.collapse-title {
		font-size: 0.88rem;
		font-weight: 600;
	}

	.collapse-summary {
		min-width: 0;
		font-size: 0.78rem;
		color: var(--text-muted);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.collapse-summary.pill {
		background: var(--bg-raised);
		border: 1px solid var(--border-mid);
		border-radius: 999px;
		padding: 2px 9px;
	}

	.collapse-body {
		padding: 16px 16px 18px;
		border-top: 1px solid color-mix(in srgb, var(--border) 50%, var(--border-strong));
		display: flex;
		flex-direction: column;
		gap: 16px;
	}

	.label {
		font-size: 0.82rem;
		color: var(--text-secondary);
	}

	.type-select {
		align-self: flex-start;
		min-width: 240px;
	}

	.optional {
		font-weight: normal;
		opacity: 0.7;
	}

	.required {
		font-weight: normal;
		font-size: 0.82rem;
		color: var(--accent);
	}

	.workdir-row {
		display: flex;
		gap: 6px;
	}

	.workdir-input {
		flex: 1;
		min-width: 0;
	}

	.hint {
		font-style: italic;
	}

	.running-note {
		margin: 0 0 8px;
		font-size: 0.8rem;
		color: var(--text-secondary);
	}

	.editor-error {
		flex: none;
		margin: 0 20px 4px;
	}

	/* Docked action footer (never scrolls out of view). */
	.actions {
		flex: none;
		display: flex;
		justify-content: space-between;
		align-items: center;
		padding: 12px 20px;
		border-top: 1px solid var(--border);
		background: var(--bg-primary);
	}

	.actions-left,
	.actions-right {
		display: flex;
		gap: 8px;
	}

	@media (max-width: 720px) {
		.editor-scroll {
			padding: 12px 10px 8px;
		}

		.collapse-body {
			padding: 12px;
		}

		.type-select {
			min-width: 0;
			max-width: 100%;
		}

		.editor-error {
			margin: 0 10px 4px;
		}

		.running-note {
			padding: 0 10px;
		}

		/* Delete, Duplicate, Cancel and Save, beside the history's strip. */
		.actions {
			flex-wrap: wrap;
			gap: 8px;
			padding: 10px;
		}

		.actions-right {
			margin-left: auto;
		}
	}
</style>
