/**
 * Job-type plugin contract (job-plugins Phase 02).
 *
 * A job type is a self-contained module under `types/<id>/` that registers a
 * `JobTypeDefinition` describing everything the shared machinery needs: picker
 * metadata, the editor form section, the step planner, and the pipeline. The
 * runner builds one `JobRunContext` per run and hands it to the pipeline —
 * run-scoped capabilities only, never the runner's module state.
 *
 * Deliberately minimal: fields are added when their first consumer converts
 * (badge/run-button rules, tool categories, prompt scopes → Phase 03;
 * `type_config` parsing and a typed editor-props contract → Phase 04).
 */

import type { Component } from 'svelte';
import type { EphemeralTurnOptions, EphemeralTurnResult } from '#lib/agent/runEphemeralTurn.ts';
import type { JobStepInput, JobSummary, JobType, JobWithSteps } from '#lib/stores/jobs.svelte.ts';
import type { RunStatus, RunStepState, RunTrigger } from '#lib/agent/jobs/runner.svelte.ts';
import type { ResultSchema } from '#lib/agent/jobs/cardResult.ts';
import type { ModelColumns } from '#lib/agent/jobs/chainModel.ts';
import type { JobModelForm } from '#lib/agent/jobs/jobModelForm.ts';
import type { NewCard } from '#lib/notebooks/api.ts';
import type { NotebookUpdate } from '#lib/agent/jobs/notebookOutput.ts';

/** One planned display/execution step of a run (see the runner's planSteps). */
export interface PlannedStep {
	authored: string;
	deepResearch: boolean;
	/**
	 * Prompt to display as "rendered" before the step runs. Research step 0 has
	 * no prepend so it shows as-authored; steps that render at execution time
	 * (audit sample wrapping, guided stages) leave this unset.
	 */
	initialRendered?: string;
	/**
	 * Stage description shown in the run view INSTEAD of the prompt text —
	 * for types whose steps are named stages (guided planning), not prompts.
	 */
	description?: string;
}

/** Everything a pipeline needs from the runner, bound to one run. */
export interface JobRunContext {
	job: JobWithSteps;
	runId: number;
	abort: AbortController;
	/** How the run started — pipelines that need a human at kickoff (the
	 *  coding preflight) refuse 'scheduled' runs with a clear error. */
	trigger: RunTrigger;
	/** One ephemeral agent turn under the job harness (slot, auto-approve, backend). */
	runJobTurn: (
		opts: Omit<EphemeralTurnOptions, 'workingDir' | 'backend' | 'signal' | 'jobSubtasks'> & {
			/**
			 * What kind of turn this is, for the per-kind token split on the
			 * step's stats. Free-form and pipeline-owned — "planning.write",
			 * "verify.review". Omit and the turn's calls are counted in the
			 * step total but attributed to no kind.
			 */
			turnKind?: string;
			/**
			 * Run this turn on another model than the job's: its backend, its
			 * inference slot lane, and (unless `visionSupported` is passed) its
			 * vision. The job's reasoning and sampling policy still applies.
			 */
			model?: ModelColumns;
			/**
			 * Run this turn's tools in this folder instead of the job's (a
			 * request's own worktree). The job's folder still decides which
			 * runs may start together.
			 */
			workingDir?: string;
		}
	) => Promise<EphemeralTurnResult>;
	patchStep: (stepIndex: number, patch: Partial<RunStepState>) => void;
	buildStreamCallbacks: (
		stepIndex: number
	) => Pick<
		EphemeralTurnOptions,
		'onAssistantDelta' | 'onToolStart' | 'onToolEnd' | 'onSubtaskUpdate'
	>;
	setCurrentStepIndex: (stepIndex: number) => void;
	/** The step that was live when an error/cancel propagated (0 if unknown). */
	liveStepIndex: () => number;
	stepAuthored: (stepIndex: number) => string;
	/** False once this run is no longer the runner's current run. */
	isLive: () => boolean;
	contextSize: () => number;
	visionSupported: () => boolean;
	/** What a model a turn may run on is: its label for display, vision and context size. */
	describeModel: (columns: ModelColumns) => { label: string; vision: boolean; contextSize: number };
	finalizeRun: (status: RunStatus, error: string | null) => void;
	/** Runner-owned cleanup (clear the active abort, drain the queue). Call exactly once, when the pipeline settles. */
	onSettled: () => void;
	/**
	 * Queue another job as a `chained` run, returning its run id or null when
	 * it could not start (unknown job, or a job type unavailable on this
	 * platform).
	 *
	 * Provided by the runner rather than imported by the pipeline: the runner
	 * already imports every pipeline through the type registry, so a pipeline
	 * importing `enqueue` back out of the runner is a cycle — one that only
	 * surfaces when something imports a job definition directly.
	 */
	startChainedRun: (jobId: number) => Promise<number | null>;
	/**
	 * Stop another job's run: cancel it when it is running, or take it out of
	 * the queue (marked cancelled) when it is queued. Provided by the runner
	 * for the same reason as `startChainedRun`.
	 */
	cancelRun: (runId: number, jobId: number) => Promise<void>;
	/**
	 * Store the run's structured result (a Home card job's `{ items }`). Await
	 * it before `finalizeRun`, so the finished run carries it.
	 */
	setResult: (value: unknown) => Promise<void>;
}

/**
 * Every type's editor section receives the same props (declare the subset it
 * uses): `config` — the type's editor state, from configDefaults/configFromJob
 * (bindable; mutate properties or reassign); `steps` — the job's authored
 * steps (bindable); `jobName` — read-only, for types that derive defaults
 * from it. Each editor casts `config` to its own state interface.
 */
export interface JobTypeEditorProps {
	config: Record<string, unknown>;
	steps: JobStepInput[];
	jobName: string;
	/**
	 * The job's working dir as currently typed in the shared section — live,
	 * not the saved value. Types whose config is expressed relative to it (the
	 * coding plan dir) need it to offer a directory picker rooted correctly and
	 * to detect the project's stack. May be blank: the editor can be open
	 * before a working dir is chosen.
	 */
	workingDir: string;
	/** The job being edited, or 'new' before its first save. */
	jobId: number | 'new';
	/**
	 * The job's own model as currently set in the editor — live, not saved.
	 * For types whose stage rows say "Same as this job" and need to know what
	 * that model is (whether it can see).
	 */
	jobModel: JobModelForm;
}
// Loose component typing: editors declare a subset of JobTypeEditorProps.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export type JobTypeEditor = Component<any>;

/** What a type's `validate` sees on save — shared fields plus its own config. */
export interface JobValidateInput {
	/** The job being saved; absent for a new one. */
	jobId?: number;
	name: string;
	workingDir: string;
	steps: JobStepInput[];
	config: Record<string, unknown>;
}

/**
 * How `propose_job` (`agent/tools/propose-job.ts`) fills a job of this type
 * in from a chat. The chat drafts it; the user saves and runs it.
 */
export interface JobProposal {
	/**
	 * The editor-state keys a chat may set, each with one line for the
	 * model. Anything else stays at its default: a chain's own fields, and the
	 * per-stage models, are not a chat's to choose.
	 */
	settings: Record<string, ProposalSetting>;
	/**
	 * Where the chat's brief goes: what the type starts from in place of its
	 * own interview. Absent = the brief becomes the job's description.
	 */
	brief?: (draft: ProposedFields, brief: string) => ProposedFields;
	/**
	 * The config as the type keeps it, after the chat's settings are laid over
	 * the defaults: for a setting that is a list, whose shape the per-setting
	 * check can't see.
	 */
	normalize?: (config: Record<string, unknown>) => Record<string, unknown>;
	/** False for a type that works in no folder of its own: the draft gets none, whatever the chat's. */
	workingDir?: false;
	/** For a type that reads a spec file: where it goes, and what is wrong with one. */
	spec?: {
		/** The path, relative to the working folder, for this config. */
		path: (config: Record<string, unknown>) => string;
		/** Problems with the text, empty when the type can read it. */
		problems: (text: string) => string[];
		/** The config pointed at the spec, for a type whose blank path means "no spec". */
		select?: (config: Record<string, unknown>) => Record<string, unknown>;
	};
}

/** One setting a chat may set. Its type is its default's. */
export interface ProposalSetting {
	help: string;
	/** The values a string setting takes. */
	values?: readonly string[];
}

/** The parts of a draft a proposal's `brief` may change. */
export interface ProposedFields {
	config: Record<string, unknown>;
	steps: JobStepInput[];
}

/** One registered job type. */
export interface JobTypeDefinition {
	/** The persisted jobs.job_type value. */
	id: JobType;
	/** Picker title. */
	label: string;
	/** Picker card / hint description. */
	description: string;
	/** JobList badge text; defaults to the raw job_type value. */
	badgeLabel?: string;
	/** Extra CSS class on the JobList badge for a type-specific tint.
	 *  Unset = the standard accent badge (all current types). */
	badgeTone?: string;
	/**
	 * Whether runs execute the job's authored steps. True types can't run with
	 * zero steps (enqueue guard + JobList run-button); false types (guided
	 * planning) drive their own stages and ignore authored steps.
	 */
	hasPlannedSteps: boolean;
	/** Extra text after the schedule summary in the JobList row (research: step count). */
	listMeta?: (job: JobSummary) => string;
	/**
	 * Whether this type can run on a schedule. False for types whose runs
	 * interview the user (guided planning, autonomous coding): with nobody
	 * present the run parks on a question modal and holds the runner while
	 * everything else queues behind it. False hides the schedule field in the
	 * editor and makes the scheduler skip the job. Absent = schedulable.
	 */
	supportsSchedule?: boolean;
	/**
	 * A Home card's job: its model turns wait while the lane has any chat,
	 * Code or other foreground turn, so a card never holds up the user.
	 */
	background?: boolean;
	/** What one item of the run's `{ items }` result holds (see `cardResult.ts`). */
	resultSchema?: ResultSchema;
	/**
	 * A finished run's result (what it gave `ctx.setResult`) as notebook
	 * cards, for the run view's Save to notebook. Built from the result, not
	 * by a model; an empty list when there is nothing to save. Absent = the
	 * type offers no Save to notebook.
	 */
	notebookCards?: (result: unknown) => NewCard[];
	/**
	 * The changes that bring a notebook a job keeps up to date in line with a
	 * run's result; given no cards, the cards to start it with. Absent = the
	 * type offers only a new notebook each run.
	 */
	notebookUpdate?: NotebookUpdate;
	/**
	 * Platform gate. When it resolves false the type is hidden from the
	 * picker (types/availability caches the answer for sync UI reads) and
	 * enqueue refuses runs. Absent = available everywhere.
	 */
	available?: () => Promise<boolean>;
	/**
	 * When set, the working directory is required for this type and this
	 * string is the field's placeholder. Absent = optional (research).
	 */
	workingDirPlaceholder?: string;
	/** Type-specific section of the job editor form (see JobTypeEditorProps). */
	Editor: JobTypeEditor;
	/** Fresh editor state for a NEW job of this type. */
	configDefaults: () => Record<string, unknown>;
	/** Editor state from a persisted job's type_config JSON. */
	configFromJob: (typeConfig: string | null) => Record<string, unknown>;
	/** Editor state → the type_config column value (null = no config). */
	configToJson: (config: Record<string, unknown>) => string | null;
	/** Save-time validation; return the error message or null when valid. */
	validate?: (input: JobValidateInput) => string | null;
	/**
	 * The type section's required fields that are still empty, by label. The
	 * editor badges its section header with the count before anyone presses
	 * Save. Name and working directory are the editor's own, so leave them
	 * out. Every field listed here must also fail `validate`.
	 */
	missingRequired?: (input: JobValidateInput) => string[];
	/**
	 * Authored steps to persist on save. Default: prompts trimmed, empties
	 * dropped. Audit overrides to persist exactly one step (its prompt).
	 */
	persistSteps?: (steps: JobStepInput[]) => JobStepInput[];
	/** What a chat may fill in through `propose_job`. Absent = it can't propose this type. */
	propose?: JobProposal;
	/**
	 * Whether a run that ended this way can be picked up by running the job
	 * again: the run view then offers **Resume**, which starts a manual run.
	 * For types whose runs keep their progress on disk. Absent = never.
	 */
	canResume?: (run: { status: string }, job: JobWithSteps) => boolean;
	/** The display/execution step list a fresh run starts with. */
	planSteps: (job: JobWithSteps) => PlannedStep[];
	/** Execute one run. Must finalize the run and call ctx.onSettled() when done. */
	runPipeline: (ctx: JobRunContext) => Promise<void>;
}
