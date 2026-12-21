/**
 * Job-type plugin contract (job-plugins Phase 02).
 *
 * A job type is a self-contained module under `types/<id>/` that registers a
 * `JobTypeDefinition` describing what the window needs to create, edit, list
 * and show its jobs: picker metadata, the editor form section, config
 * parsing and validation, and how a run's result becomes notebook cards.
 * `haruspex-core` runs every type.
 *
 * Deliberately minimal: fields are added when their first consumer converts
 * (badge/run-button rules, tool categories, prompt scopes → Phase 03;
 * `type_config` parsing and a typed editor-props contract → Phase 04).
 */

import type { Component } from 'svelte';
import type { JobStepInput, JobSummary, JobType, JobWithSteps } from '#lib/stores/jobs.svelte.ts';
import type { ResultSchema } from '#lib/agent/jobs/cardResult.ts';
import type { JobModelForm } from '#lib/agent/jobs/jobModelForm.ts';
import type { NewCard } from '#lib/notebooks/api.ts';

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
	/** What one item of the run's `{ items }` result holds (see `cardResult.ts`). */
	resultSchema?: ResultSchema;
	/**
	 * A finished run's stored result as notebook cards, for the run view's
	 * Save to notebook. Built from the result, not by a model; an empty list when there is nothing to save. Absent = the
	 * type offers no Save to notebook.
	 */
	notebookCards?: (result: unknown) => NewCard[];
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
	/**
	 * The working directory field's label and tooltip, for a type that uses
	 * the folder for something else (backups go in it). Absent = "Working
	 * directory" and the general tooltip.
	 */
	workingDirLabel?: { label: string; title: string };
	/**
	 * Whether this config uses the working directory. False hides the field
	 * under Where & when and leaves the folder out of its summary; the value
	 * is kept, so switching back restores it. Absent = always used.
	 */
	usesWorkingDir?: (config: Record<string, unknown>) => boolean;
	/** False for a type that runs no model: the editor hides the Model section. */
	usesModel?: false;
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
}
