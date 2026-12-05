import { invoke } from '@tauri-apps/api/core';
import type { JobTypeDefinition } from '#lib/agent/jobs/types/types.ts';
import {
	DEFAULT_MAX_TURNS,
	MAX_MAX_TURNS,
	MIN_MAX_TURNS,
	parseAutonomousCodingConfig
} from '#lib/agent/jobs/types/autonomous-coding/config.ts';
import Editor from '#lib/agent/jobs/types/autonomous-coding/Editor.svelte';

/** The editor's working state (concrete values; '' = unset). */
export interface AutonomousCodingEditorState {
	plan_dir: string;
	signing_fallback: 'unsigned' | 'skip';
	create_branch: boolean;
	use_git: boolean;
	web_research: boolean;
	max_turns: number;
	mute_preflight: boolean;
	/** Carried untouched: a chain sets these, and the editor has no fields for them. */
	open_findings: string[];
	asset_spec_path: string | null;
	missing_assets: string[];
	models_spec_path: string | null;
	missing_models: string[];
	/** Carried untouched, like the chain's fields: set by code, never by the editor. */
	confined: boolean;
}

export const autonomousCodingJobType: JobTypeDefinition = {
	id: 'autonomous_coding',
	label: 'Autonomous coding',
	description:
		'Takes a folder of plan files, resolves open decisions with you up front, then codes the project unattended — one atomic step at a time, verified and committed, until the plan is done.',
	// Runs are driven by the plan dir + preflight interview, not authored steps.
	hasPlannedSteps: false,
	// The run opens with the preflight interview — a scheduled fire would park
	// on the first question with nobody there to answer it.
	supportsSchedule: false,
	// Full-shell job type: only offered where the shell plumbing works. The
	// single choke point is shell_platform_supported() — no other platform
	// checks belong in this module (see the Code-mode × Windows notes).
	available: async () => {
		try {
			return await invoke<boolean>('shell_platform_supported');
		} catch {
			return false;
		}
	},
	workingDirPlaceholder: 'Absolute path to the project to build in',
	Editor,
	configDefaults: (): AutonomousCodingEditorState & Record<string, unknown> => ({
		plan_dir: '',
		signing_fallback: 'unsigned',
		create_branch: true,
		web_research: true,
		use_git: true,
		max_turns: DEFAULT_MAX_TURNS,
		mute_preflight: false,
		open_findings: [],
		asset_spec_path: null,
		missing_assets: [],
		models_spec_path: null,
		missing_models: [],
		confined: false
	}),
	configFromJob: (typeConfig) => {
		const c = parseAutonomousCodingConfig(typeConfig);
		return {
			plan_dir: c.plan_dir ?? '',
			signing_fallback: c.signing_fallback ?? 'unsigned',
			create_branch: c.create_branch ?? true,
			web_research: c.web_research ?? true,
			use_git: c.use_git ?? true,
			max_turns: c.max_turns ?? DEFAULT_MAX_TURNS,
			mute_preflight: c.mute_preflight ?? false,
			open_findings: c.open_findings,
			asset_spec_path: c.asset_spec_path,
			missing_assets: c.missing_assets,
			models_spec_path: c.models_spec_path,
			missing_models: c.missing_models,
			confined: c.confined ?? false
		};
	},
	configToJson: (config) => {
		const s = config as unknown as AutonomousCodingEditorState;
		return JSON.stringify({
			plan_dir: s.plan_dir.trim() || undefined,
			signing_fallback: s.signing_fallback,
			create_branch: s.create_branch,
			web_research: s.web_research,
			use_git: s.use_git,
			max_turns: s.max_turns,
			mute_preflight: s.mute_preflight,
			// Saving from the editor used to drop these, so a chain's coding job
			// edited by hand lost the plan review's findings and its art.
			open_findings: s.open_findings?.length ? s.open_findings : undefined,
			asset_spec_path: s.asset_spec_path ?? undefined,
			missing_assets: s.missing_assets?.length ? s.missing_assets : undefined,
			models_spec_path: s.models_spec_path ?? undefined,
			missing_models: s.missing_models?.length ? s.missing_models : undefined,
			confined: s.confined || undefined
		});
	},
	validate: ({ workingDir, config }) => {
		const s = config as unknown as AutonomousCodingEditorState;
		if (!workingDir.trim())
			return 'Autonomous coding needs a working directory — the project to build in.';
		if (!s.plan_dir.trim()) return 'A plan directory is required — the folder of plan files.';
		if (!Number.isFinite(s.max_turns) || s.max_turns < MIN_MAX_TURNS || s.max_turns > MAX_MAX_TURNS)
			return `Max model steps per turn must be between ${MIN_MAX_TURNS} and ${MAX_MAX_TURNS}.`;
		return null;
	},
	missingRequired: ({ config }) =>
		(config as unknown as AutonomousCodingEditorState).plan_dir.trim() ? [] : ['Plan directory'],
	// The plan files are the brief: the run reads them, so the chat's brief is
	// kept as the job's description.
	propose: {
		settings: {
			plan_dir: { help: 'The folder of plan files, relative to the working folder. Required.' },
			use_git: { help: 'Use git at all. Default true.' },
			create_branch: { help: 'Commit on a new branch. Default true.' },
			web_research: { help: 'The preflight interview may search the web. Default true.' },
			mute_preflight: {
				help: 'Settle open decisions without asking, for a plan whose questions the chat already answered. Default false.'
			},
			max_turns: { help: `Model steps per coding turn, ${MIN_MAX_TURNS} to ${MAX_MAX_TURNS}.` }
		}
	}
};
