import { invoke } from '@tauri-apps/api/core';
import { isAbortError } from '#lib/utils/error.ts';
import {
	ctxCwd,
	ctxShell,
	ctxWslDistroArg,
	labelArg,
	toolInvokeError,
	waitOnUser
} from '#lib/agent/tools/_helpers.ts';
import { registerTool } from '#lib/agent/tools/registry.ts';
import { noteCommandRan, toolError, toolResult } from '#lib/agent/tools/types.ts';
import type { CommandSandbox } from '#lib/ipc/gen/CommandSandbox.ts';
import type { ToolContext, ToolExecOutput } from '#lib/agent/tools/types.ts';
import { getSettings } from '#lib/stores/settings.ts';
import { classifyShellRisk, type RiskMatch } from '#lib/shell/riskyCommands.ts';
import { checkBoundary, protectedTargets, reportBoundaryRefusal } from '#lib/shell/boundary.ts';
import { isAutoApproveActive } from '#lib/stores/approvalOverride.ts';
import {
	askCommandApproval,
	isSessionApproved,
	approveSession,
	codeApprovalKey,
	SHELL_APPROVAL_KEY
} from '#lib/stores/codeCommandApproval.svelte.ts';
import {
	runInPty,
	runInPtyBackground,
	shouldUsePty,
	spillIfLarge
} from '#lib/agent/tools/_ptyExec.ts';
import { registerWatch } from '#lib/shell/backgroundWatch.ts';
import { trackUnwatched } from '#lib/shell/backgroundMemory.ts';
import { startCodeBackground } from '#lib/agent/tools/command.ts';
import { ttyHintFor } from '#lib/code/ttyHint.ts';
import { COMMAND_DENIED_RESULT } from '#lib/code/commandResult.ts';
import { isReadOnlyCommand } from '#lib/code/readOnlyCommand.ts';
import { withLocalScopeNote } from '#lib/agent/tools/_nestedSession.ts';
import type { RunCommandResult } from '#lib/ipc/gen/RunCommandResult.ts';
import type { ShellSelection } from '#lib/ipc/gen/ShellSelection.ts';
import { commandMemoryLimitPercent, outOfMemoryNote } from '#lib/shell/memoryLimit.ts';
import type { GrepResult } from '#lib/ipc/gen/GrepResult.ts';
import type { GlobResult } from '#lib/ipc/gen/GlobResult.ts';

/** Whose "allow for this session" applies: the Code-tab session's, else the Shell's. */
function approvalKey(ctx: ToolContext): string {
	return ctx.codeSessionId ? codeApprovalKey(ctx.codeSessionId) : SHELL_APPROVAL_KEY;
}

/**
 * The project boundary alone: `'ok'` when the command stays inside the
 * project, else the attended approval prompt (never "for the session") or,
 * unattended, a refusal. `ensureCommandApproved` runs it first; `open_in_shell`
 * runs only this, since the user pressing Enter is its risk approval.
 */
export async function checkCommandBoundary(
	command: string,
	ctx: ToolContext
): Promise<'ok' | { message: string }> {
	const targets = await protectedTargets({ wsl: !!ctxWslDistroArg(ctx).wslDistro });
	const boundary = targets ? checkBoundary(command, targets, ctxCwd(ctx)) : null;
	if (!boundary?.matched) return 'ok';
	if (isAutoApproveActive() && !ctx.interactive) {
		reportBoundaryRefusal({ command, reasons: boundary.reasons });
		return {
			message: toolError(
				`Command blocked: it reaches outside this project (${boundary.reasons.join('; ')}). ` +
					`The project directory is your boundary — if you are blocked by something ` +
					`outside it, say so in your report instead of working around it. Do not retry ` +
					`this command.`
			)
		};
	}
	// Attended: always ask, whatever was allowed for the session.
	const extra = classifyShellRisk(command);
	const boundaryReasons: RiskMatch[] = boundary.reasons.map((description) => ({
		label: 'outside the project',
		description
	}));
	return askAboutCommand(command, [...boundaryReasons, ...(extra.matched ? extra.reasons : [])], {
		sessionKey: null,
		ctx
	});
}

/**
 * Run the risk-classifier approval gate. Returns `'ok'` to proceed, or a
 * `{ message }` tool result to return instead (denied, or the approval prompt
 * errored). Auto-approve and per-session approval short-circuit the prompt.
 */
async function ensureCommandApproved(
	command: string,
	ctx: ToolContext
): Promise<'ok' | { message: string }> {
	// The boundary comes first, ahead of every shortcut below: auto-approve
	// and "allow for this session" are exactly how an unattended run used to
	// reach Haruspex's own database and services unasked.
	const boundary = await checkCommandBoundary(command, ctx);
	if (boundary !== 'ok') return boundary;
	// A read-only session asks about every command: a "harmless" one can
	// still write. Neither auto-approve nor "for this session" skips it.
	if (ctx.codeReadOnly) {
		const risk = classifyShellRisk(command);
		return askAboutCommand(command, [READ_ONLY_REASON, ...(risk.matched ? risk.reasons : [])], {
			sessionKey: null,
			ctx
		});
	}
	if (ctx.codeAutoApprove || isSessionApproved(approvalKey(ctx))) return 'ok';
	const risk = classifyShellRisk(command);
	if (!risk.matched) return 'ok';
	// UNATTENDED job turns must never park on a modal — an approval prompt
	// with nobody at the keyboard stalled a real run for 15 minutes on an
	// `rm`. Risky commands are DENIED with guidance rather than auto-approved:
	// file writes are sandboxed to the working dir, but a shell command can
	// touch anything the user can, so the job's overwrite auto-approve does
	// not extend to it. `ctx.interactive` is the attendance signal — preflight
	// runs inside the same auto-approve scope but WITH the user present (and
	// is told to trial-run candidate commands), so it falls through to the
	// normal modal instead of being denied by a message claiming nobody is
	// there.
	if (isAutoApproveActive() && !ctx.interactive) {
		return {
			message: toolError(
				`Command blocked (${risk.reasons.map((r) => r.description).join('; ')}): risky commands are unavailable ` +
					`in unattended runs — there is nobody present to approve them. Take a safer ` +
					`route: prefer the fs_* tools for file work, and avoid destructive commands. ` +
					`Scratch files themselves are fine — write them to the scratch folder your ` +
					`instructions name and leave them there rather than cleaning up; the cleanup ` +
					`is what gets blocked. Do not retry this command.`
			)
		};
	}
	return askAboutCommand(command, risk.reasons, { sessionKey: approvalKey(ctx), ctx });
}

/** Why this turn can't start a background command, or null when it can. */
function backgroundRefusal(ctx: ToolContext): string | null {
	if (ctx.shellSandbox) {
		return "This run's commands are sandboxed, and a background one can't be. Run it in the foreground.";
	}
	if (ctx.codeReadOnly) {
		return 'Background commands are not available in a read-only session. Run it in the foreground, or describe what to run.';
	}
	return null;
}

/** Why a read-only session's command is asked about. */
const READ_ONLY_REASON: RiskMatch = {
	label: 'read-only session',
	description: 'This session only reads, so every command it runs is checked with you.'
};

/**
 * The approval modal. A boundary reason is never approvable for the session:
 * "allow everything risky for now" was given for an `rm`, not for reading
 * Haruspex's database. The prompt names who is asking, and waits behind any
 * other session's; stopping the turn withdraws it.
 */
async function askAboutCommand(
	command: string,
	reasons: RiskMatch[],
	opts: { sessionKey: string | null; ctx: ToolContext }
): Promise<'ok' | { message: string }> {
	const requester = opts.ctx.requester?.() || null;
	let choice;
	opts.ctx.onApprovalWait?.(true);
	try {
		choice = await waitOnUser(opts.ctx, () =>
			askCommandApproval({
				command,
				reasons,
				requester,
				sessionId: opts.ctx.codeSessionId ?? null,
				signal: opts.ctx.signal,
				sessionAllowed: opts.sessionKey != null
			})
		);
	} catch (e) {
		return { message: toolInvokeError('run_command approval', e) };
	} finally {
		opts.ctx.onApprovalWait?.(false);
	}
	if (choice === 'deny') {
		return { message: COMMAND_DENIED_RESULT };
	}
	if (choice === 'allow_session' && opts.sessionKey) approveSession(opts.sessionKey);
	return 'ok';
}

/**
 * Run `run_command_capture`, wiring `ctx.signal` to `run_command_cancel` so a
 * mid-command cancel actually kills the host process tree (the agent loop
 * races the tool against the abort, but that only discards our result — the
 * Rust process would keep running without this).
 */
async function runHostCommand(
	command: string,
	cwd: string,
	shell: ShellSelection | null,
	timeoutSecs: number,
	signal: AbortSignal | undefined,
	sandbox: CommandSandbox | undefined
): Promise<RunCommandResult> {
	const commandId = crypto.randomUUID();
	if (signal?.aborted) throw new DOMException('Aborted', 'AbortError');
	const onAbort = () => {
		void invoke('run_command_cancel', { commandId }).catch(() => {});
	};
	signal?.addEventListener('abort', onAbort, { once: true });
	try {
		return await invoke<RunCommandResult>('run_command_capture', {
			command,
			cwd,
			timeoutSecs,
			commandId,
			// See `ctxShell`. Null → the host default shell.
			shell,
			memoryLimitPercent: commandMemoryLimitPercent(),
			sandbox: sandbox ?? null
		});
	} finally {
		signal?.removeEventListener('abort', onAbort);
	}
}

/**
 * Said after the exit code when a command's work finished but what it left in
 * the background held its output open. Core's `run_command` says the same
 * (`STOPPED_BACKGROUND_NOTE`).
 */
export const STOPPED_BACKGROUND_NOTE =
	'Something it left running in the background (`&`) kept the output open and was stopped. To keep a server running, set background:true.';

/** Format a command result, leading with the exit code (highest signal). */
async function formatRunResult(res: RunCommandResult): Promise<string> {
	const oom = outOfMemoryNote(res);
	const exitLine = oom
		? `Exit code: ${res.exit_code ?? 'none'} (${res.duration_ms}ms). ${oom}`
		: res.killed
			? `Command killed (timeout or cancellation) after ${res.duration_ms}ms.`
			: `Exit code: ${res.exit_code ?? 'unknown'} (${res.duration_ms}ms)`;
	const header = res.stopped_background ? `${exitLine} ${STOPPED_BACKGROUND_NOTE}` : exitLine;

	// Combine streams, labeling stderr so the model can tell them apart.
	const parts: string[] = [];
	if (res.stdout.trim()) parts.push(res.stdout.replace(/\s+$/, ''));
	if (res.stderr.trim()) parts.push(`[stderr]\n${res.stderr.replace(/\s+$/, '')}`);
	const combined = parts.join('\n');
	if (!combined) {
		// Explicit so the model doesn't read "no output" as failure and re-run.
		if (!res.killed && res.exit_code === 0) return `${header} — command succeeded with no output.`;
		return `${header} (no output).`;
	}

	// Truncate-and-spill is shared with the interactive shell tools.
	return spillIfLarge(header, combined);
}

registerTool({
	category: 'exec',
	schema: {
		type: 'function',
		function: {
			name: 'run_command',
			description:
				"Run a shell command in the project. When driven from a terminal session it runs in your live interactive shell (sharing the activated venv / env / cwd) and appears in your terminal; otherwise it runs one-shot. cwd/env changes from a one-shot don't persist between calls, so one call holds everything it needs: chain with && in bash and PowerShell 7; Windows PowerShell 5.1 has no && or ||, so use ; and if ($?) { }. Output is truncated past ~16KB; if so, the full output is saved to a file path you can read with fs_read_text. For a server, watcher, or any program that does not exit on its own, set background:true (returns immediately, doesn't tie up the terminal) — add watch:true if you want to be notified when it finishes. Do NOT run such a program in the foreground; it will just time out.",
			parameters: {
				type: 'object',
				properties: {
					command: { type: 'string', description: 'The shell command to run.' },
					timeout_secs: {
						type: 'number',
						description: 'Optional timeout in seconds for this command.'
					},
					background: {
						type: 'boolean',
						description:
							'Run detached and return immediately (output goes to a temp log you can read with fs_read_text). Use for servers / long-running programs so they do not hold the terminal or block you. Requires the live terminal session.'
					},
					watch: {
						type: 'boolean',
						description:
							'Like background, but you receive a notification turn when the command finishes (with its exit code + output). Use for a long build/test/job whose result you need but do not want to sit and wait for. Do not poll — continue or wrap up; the notification will come.'
					}
				},
				required: ['command']
			}
		}
	},
	displayLabel: labelArg('command'),
	async execute(args, ctx): Promise<ToolExecOutput> {
		const command = (args.command as string)?.trim();
		if (!command) return toolResult(toolError('run_command requires a non-empty command.'));
		const root = ctxCwd(ctx);
		if (!root) return toolResult(toolError('No working directory set.'));

		const wantsBackground = args.background === true || args.watch === true;
		const noBackground = wantsBackground ? backgroundRefusal(ctx) : null;
		if (noBackground) return toolResult(toolError(noBackground));

		// One writer per folder: a command that may change files takes it.
		// Before asking, so the user isn't asked about a command that then
		// has to wait anyway.
		if (ctx.codeWriteGuard && (wantsBackground || !isReadOnlyCommand(command))) {
			const refusal = await ctx.codeWriteGuard.acquire();
			if (refusal) return toolResult(toolError(refusal));
		}

		const approval = await ensureCommandApproved(command, ctx);
		if (approval !== 'ok') return toolResult(approval.message);

		const fallbackTimeout = getSettings().codeRunCommandTimeoutSecs;
		const timeoutSecs =
			typeof args.timeout_secs === 'number' && args.timeout_secs > 0
				? Math.floor(args.timeout_secs)
				: fallbackTimeout;

		try {
			// background / watch: detach in the live PTY and return at once.
			if (wantsBackground) {
				return toolResult(await startBackground(command, root, ctx, args.watch === true));
			}
			// Drive the live PTY when in a shell session and integration is
			// available; otherwise fall back to a one-shot capture.
			// A sandboxed command never goes to the PTY, which runs outside it.
			if (!ctx.shellSandbox && ctx.shellSessionId != null && (await shouldUsePty(ctx))) {
				return toolResult(await runInPty(ctx.shellSessionId, command, timeoutSecs, ctx.signal));
			}
			const res = await runHostCommand(
				command,
				root,
				ctxShell(ctx),
				timeoutSecs,
				ctx.signal,
				ctx.shellSandbox
			);
			noteCommandRan(ctx);
			const out = await formatRunResult(res);
			// The Code tab can hand the command to a Shell tab; elsewhere the user runs it.
			const hint = ttyHintFor(res, {
				openInShell: !ctx.shellMode && !!ctx.codeSessionId && !ctx.codeRemote,
				command
			});
			return toolResult(hint ? `${out}\n\n${hint}` : out);
		} catch (e) {
			if (isAbortError(e)) throw e;
			return toolResult(toolInvokeError('run_command', e));
		}
	}
});

/**
 * Start `command` detached (run_command background/watch) and return the
 * model-facing message. In a shell session with integration it runs in the
 * live PTY; otherwise, for a Code session, as a Rust-side background process
 * (`code_bg_start`) owned by that session. For `watch`, also registers a
 * completion watcher that queues a follow-up turn.
 */
async function startBackground(
	command: string,
	root: string,
	ctx: ToolContext,
	watch: boolean
): Promise<string> {
	if (ctx.shellSessionId == null || !(await shouldUsePty(ctx))) {
		if (ctx.codeSessionId) {
			return startCodeBackground(command, root, ctx.wslDistro ?? null, ctx.codeSessionId, watch);
		}
		return toolError(
			'background/watch need the live terminal session (Code mode in the Shell tab with shell integration). Either run it normally, or start it yourself with `&`.'
		);
	}
	const handle = await runInPtyBackground(ctx.shellSessionId, command, ctx.signal);
	if (typeof handle === 'string') return handle;
	if (watch) {
		registerWatch({
			ptySessionId: ctx.shellSessionId,
			command,
			logPath: handle.logPath,
			donePath: handle.donePath,
			...ctxWslDistroArg(ctx),
			...(handle.oomKillsAtStart != null && { oomKillsAtStart: handle.oomKillsAtStart }),
			startedAtMs: Date.now()
		});
		return (
			`Started in the background with watch on (PID ${handle.pid}). Output is collecting in ${handle.logPath}. ` +
			`You'll get a notification turn here when it finishes — do NOT poll for it; continue with other work or wrap up.`
		);
	}
	if (handle.oomKillsAtStart != null) {
		trackUnwatched({
			ptySessionId: ctx.shellSessionId,
			logPath: handle.logPath,
			donePath: handle.donePath,
			...ctxWslDistroArg(ctx),
			killsAtStart: handle.oomKillsAtStart
		});
	}
	return (
		`Started in the background (PID ${handle.pid}). Output → ${handle.logPath} (read it with fs_read_text). ` +
		`Not watched, so check on it yourself with shell_read / fs_read_text; stop it with \`kill ${handle.pid}\`.`
	);
}

function formatGrep(res: GrepResult, mode: { count: boolean; filesOnly: boolean }): string {
	const trunc = (label: string) =>
		res.truncated ? [`… (truncated — narrow the pattern or path; ${label})`] : [];

	if (mode.count) {
		if (res.counts.length === 0) return 'No matches.';
		const lines = res.counts.map((c) => `${c.path}: ${c.count}`);
		lines.push(
			`Total: ${res.total} in ${res.counts.length} file${res.counts.length === 1 ? '' : 's'}`
		);
		return [...lines, ...trunc('count capped')].join('\n');
	}
	if (mode.filesOnly) {
		if (res.files.length === 0) return 'No matches.';
		return [...res.files, ...trunc('file list capped')].join('\n');
	}
	if (res.matches.length === 0) return 'No matches.';
	// Context lines use a '-' separator (grep -C convention); matches use ':'.
	const lines = res.matches.map((m) => `${m.path}${m.is_match ? ':' : '-'}${m.line}: ${m.text}`);
	return [...lines, ...trunc('match cap reached')].join('\n');
}

registerTool({
	category: 'fs',
	schema: {
		type: 'function',
		function: {
			name: 'code_grep',
			description:
				'Search file CONTENTS across the project (gitignore-aware). Returns file:line: matched-line locations, not file bodies. Prefer this over running `grep` via run_command — it skips gitignored files and avoids spawning a process. Supports exclude globs, count-only, files-only, and context lines (see params). Find where something is defined or used, then fs_read_text those lines.',
			parameters: {
				type: 'object',
				properties: {
					pattern: { type: 'string', description: 'Text or regular expression.' },
					path: { type: 'string', description: 'Optional subdirectory to limit the search.' },
					glob: {
						type: 'string',
						description: 'Optional file filter, e.g. "*.rs" or path glob "src/**/*.ts".'
					},
					exclude: {
						type: 'string',
						description:
							'Optional glob of files to EXCLUDE, e.g. "*_test.go" or path glob "vendor/**".'
					},
					ignore_case: { type: 'boolean', description: 'Case-insensitive when true.' },
					count: {
						type: 'boolean',
						description: 'Return per-file match counts + total instead of lines (like grep -c).'
					},
					files_only: {
						type: 'boolean',
						description: 'Return only the files that contain a match (like grep -l).'
					},
					context: {
						type: 'number',
						description: 'Include this many lines before/after each match (like grep -C).'
					}
				},
				required: ['pattern']
			}
		}
	},
	displayLabel: labelArg('pattern'),
	async execute(args, ctx): Promise<ToolExecOutput> {
		const root = ctxCwd(ctx);
		if (!root) return toolResult(toolError('No working directory set.'));
		try {
			const res = await invoke<GrepResult>('code_grep', {
				root,
				pattern: args.pattern as string,
				path: (args.path as string) ?? null,
				glob: (args.glob as string) ?? null,
				exclude: (args.exclude as string) ?? null,
				ignoreCase: (args.ignore_case as boolean) ?? null,
				maxMatches: null,
				count: (args.count as boolean) ?? null,
				filesOnly: (args.files_only as boolean) ?? null,
				context: (args.context as number) ?? null,
				...ctxWslDistroArg(ctx)
			});
			// Searched the LOCAL tree rooted at the tracked shell cwd — which is
			// the wrong tree once the terminal has ssh'd elsewhere.
			const out = formatGrep(res, {
				count: (args.count as boolean) ?? false,
				filesOnly: (args.files_only as boolean) ?? false
			});
			return toolResult(await withLocalScopeNote(out, ctx));
		} catch (e) {
			return toolResult(toolInvokeError('code_grep', e));
		}
	}
});

function formatGlob(res: GlobResult): string {
	if (res.paths.length === 0) return 'No files match.';
	const lines = [...res.paths];
	if (res.truncated) {
		lines.push(`… (truncated at ${res.paths.length} files — narrow the pattern)`);
	}
	return lines.join('\n');
}

registerTool({
	category: 'fs',
	schema: {
		type: 'function',
		function: {
			name: 'code_glob',
			description:
				'Find files by path glob across the project (gitignore-aware). Returns file paths only.',
			parameters: {
				type: 'object',
				properties: {
					pattern: {
						type: 'string',
						description: 'Glob, e.g. "src/**/*.ts" or "**/Cargo.toml".'
					}
				},
				required: ['pattern']
			}
		}
	},
	displayLabel: labelArg('pattern'),
	async execute(args, ctx): Promise<ToolExecOutput> {
		const root = ctxCwd(ctx);
		if (!root) return toolResult(toolError('No working directory set.'));
		try {
			const res = await invoke<GlobResult>('code_glob', {
				root,
				pattern: args.pattern as string,
				maxResults: null,
				...ctxWslDistroArg(ctx)
			});
			return toolResult(await withLocalScopeNote(formatGlob(res), ctx));
		} catch (e) {
			return toolResult(toolInvokeError('code_glob', e));
		}
	}
});
