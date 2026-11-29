/**
 * A fix plan's Checks: the build and test commands its `## Checks` section
 * names, run by Haruspex itself in the `NoNetwork` sandbox after the coding
 * run and before the push. The model's own word that the tests pass is not
 * enough to push on.
 */
import { invoke } from '@tauri-apps/api/core';
import { extractDecisionCommand } from '#lib/agent/jobs/types/autonomous-coding/planParse.ts';
import { commandMemoryLimitPercent } from '#lib/shell/memoryLimit.ts';
import { CHECKS_HEADING } from '#lib/agent/jobs/types/github-requests/prompt.ts';

/** The longest the checks may run. */
export const CHECKS_TIMEOUT_SECS = 1800;
/** How much of the output a failure comment quotes. */
export const TAIL_LINES = 40;

interface CaptureResult {
	stdout: string;
	stderr: string;
	exit_code: number | null;
	killed: boolean;
}

export type ChecksResult = { ok: true } | { ok: false; tail: string };

/** The plan's Checks block, or null when it has none (or an empty one). */
export function checksBlock(plan: string): string | null {
	const block = extractDecisionCommand(plan, CHECKS_HEADING)?.trim();
	return block ? block : null;
}

/** `text` quoted for a POSIX shell. */
function shellQuote(text: string): string {
	return `'${text.replace(/'/g, `'\\''`)}'`;
}

/** The last `TAIL_LINES` lines of the output, stderr after stdout. */
export function outputTail(r: { stdout: string; stderr: string }): string {
	const lines = `${r.stdout.trimEnd()}\n${r.stderr.trimEnd()}`.trim().split('\n');
	return lines.slice(-TAIL_LINES).join('\n');
}

/**
 * Run the whole block as one `sh -e` script in `worktree`, network off, so
 * `cd`, comments and `\` continuations work as in a script and the first
 * failing command stops it.
 */
export async function runChecks(worktree: string, block: string): Promise<ChecksResult> {
	const r = await invoke<CaptureResult>('run_command_capture', {
		command: `sh -e -c ${shellQuote(block)}`,
		cwd: worktree,
		timeoutSecs: CHECKS_TIMEOUT_SECS,
		commandId: crypto.randomUUID(),
		shell: null,
		memoryLimitPercent: commandMemoryLimitPercent(),
		sandbox: 'NoNetwork'
	});
	if (r.exit_code === 0 && !r.killed) return { ok: true };
	const tail = outputTail(r);
	const why = r.killed ? `Stopped after ${CHECKS_TIMEOUT_SECS / 60} minutes.` : '';
	return { ok: false, tail: [tail, why].filter(Boolean).join('\n') || '(no output)' };
}
