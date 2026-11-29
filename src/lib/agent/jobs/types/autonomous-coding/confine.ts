/**
 * Confined autonomous-coding runs (`confined: true`, set by a GitHub
 * request's fix). Every turn keeps only the project tools and
 * `haruspex_docs` and runs its commands in the `NoNetwork` sandbox; the
 * runner's own git runs there too.
 */
import { invoke } from '@tauri-apps/api/core';
import type { CommandSandbox } from '#lib/ipc/gen/CommandSandbox.ts';
import type { SandboxProbe } from '#lib/ipc/gen/SandboxProbe.ts';
import type { JobWithSteps } from '#lib/stores/jobs.svelte.ts';
import type { JobRunContext } from '#lib/agent/jobs/types/types.ts';
import { PROJECT_READ_TOOLS, PROJECT_WRITE_TOOLS } from '#lib/agent/jobs/readTools.ts';
import {
	SUBMIT_ITERATION_RESULT_TOOL,
	SUBMIT_PHASE_RESULT_TOOL,
	SUBMIT_PREFLIGHT_TOOL,
	SUBMIT_TASK_LIST_TOOL
} from '#lib/agent/tools/coding.ts';
import { parseAutonomousCodingConfig } from '#lib/agent/jobs/types/autonomous-coding/config.ts';

/**
 * What a confined run's turns may keep of a stage's tools: the project's
 * read, write and shell tools, the stage's own result tool, the question
 * tool, and `haruspex_docs`. Web research, `delegate` (a subtask runs its
 * own commands) and everything else drop out.
 */
const CONFINED_TOOLS = new Set<string>([
	...PROJECT_READ_TOOLS,
	...PROJECT_WRITE_TOOLS,
	'fs_read_pdf',
	'ask_user_question',
	'haruspex_docs',
	SUBMIT_PREFLIGHT_TOOL,
	SUBMIT_TASK_LIST_TOOL,
	SUBMIT_ITERATION_RESULT_TOOL,
	SUBMIT_PHASE_RESULT_TOOL
]);

/** A stage's allowlist as a confined run gets it, with `haruspex_docs` added. */
export function confinedAllowlist(tools: Iterable<string> | undefined): string[] {
	const wanted = tools ? [...tools] : [...PROJECT_READ_TOOLS, ...PROJECT_WRITE_TOOLS];
	return [...new Set([...wanted, 'haruspex_docs'])].filter((t) => CONFINED_TOOLS.has(t));
}

/** `ctx` with every turn confined: the narrowed tools, and the sandbox for its commands. */
export function confineTurns(ctx: JobRunContext): JobRunContext {
	return {
		...ctx,
		runJobTurn: (opts) =>
			ctx.runJobTurn({
				...opts,
				toolAllowlist: confinedAllowlist(opts.toolAllowlist),
				shellSandbox: 'NoNetwork'
			})
	};
}

/** Refuse a confined run where the sandbox doesn't work, before anything runs. */
export async function requireSandbox(): Promise<void> {
	const probe = await invoke<SandboxProbe | null>('command_sandbox_probe');
	if (!probe?.available) {
		throw new Error(`Network sandbox unavailable: ${probe?.reason ?? 'no reason given'}`);
	}
}

/**
 * The sandbox for a runner command in this job's folder. Read from the job
 * each time, not passed down, so no git call can miss it.
 */
export function commandSandboxFor(job: JobWithSteps): CommandSandbox | null {
	return parseAutonomousCodingConfig(job.type_config).confined ? 'NoNetwork' : null;
}
