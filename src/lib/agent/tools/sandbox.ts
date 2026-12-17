import { runPython, installPackage, resetSandbox, jobSandboxId } from '#lib/sandbox/sandbox.ts';
import { lintSandboxCode, formatLintFailure } from '#lib/sandbox/lint.ts';
import { registerTool } from '#lib/agent/tools/registry.ts';
import { toolResult, toolError, type ToolContext } from '#lib/agent/tools/types.ts';
import { getSettings } from '#lib/stores/settings.ts';
import {
	askApproval,
	isChatSandboxApproved,
	approveChatSandbox
} from '#lib/stores/sandboxApproval.svelte.ts';
import { errMessage } from '#lib/utils/error.ts';
import { formatSandboxResult } from '#lib/sandbox/formatResult.ts';
import { waitOnUser } from '#lib/agent/tools/_helpers.ts';

/**
 * The sandbox the call uses: a job run's own, or the chat turn's. Never the
 * open chat's: a job's Python would share that chat's globals and files, and
 * ride on its "Allow for chat" approval.
 */
function sandboxIdFor(ctx: ToolContext): string | null {
	if (ctx.jobRunId !== undefined) return jobSandboxId(ctx.jobRunId);
	return ctx.conversationId ?? null;
}

const NO_CHAT = 'The Python sandbox runs only in a chat or a job.';

function firstLine(code: string, max = 60): string {
	const line = code.split('\n')[0]?.trim() ?? '';
	return line.length > max ? line.slice(0, max - 1) + '…' : line;
}

registerTool({
	category: 'sandbox',
	schema: {
		type: 'function',
		function: {
			name: 'run_python',
			description:
				'Execute Python code in a sandboxed Python environment on this computer. Each call is a fresh process: variables and imports do not carry over between calls, but files written to the current folder do, until reset_python. ' +
				'Preinstalled: numpy, pandas, matplotlib, scipy, pillow, openpyxl, python-docx, requests. Other packages are not installed automatically, and the code has no network access unless the user allowed it. ' +
				'OUTPUT: stdout and stderr, plus the names of files the run created. A matplotlib figure shows in chat as a picture: call `plt.show()` or leave it open when the run ends. Never put a markdown image link to a saved file in your reply — it will not display. ' +
				'Print what you want to see; the value of the last expression is not shown. Your code must finish within the timeout (default 60s).',
			parameters: {
				type: 'object',
				properties: {
					code: {
						type: 'string',
						description: 'Python source to execute. Multiple statements are fine.'
					}
				},
				required: ['code']
			}
		}
	},
	displayLabel: (args) => firstLine((args.code as string) || ''),
	async execute(args, ctx) {
		const code = args.code;
		if (typeof code !== 'string' || !code.trim()) {
			return toolResult(toolError('Missing or empty `code` argument'));
		}
		const chatId = sandboxIdFor(ctx);
		if (!chatId) return toolResult(toolError(NO_CHAT));
		const mode = getSettings().sandboxApproval;
		// 'off' bypasses; 'once-per-chat' bypasses if the user has already
		// approved this chat. 'every-run' always prompts. A job's tools run
		// without asking: writing the job approved them.
		const needsPrompt =
			ctx.jobRunId === undefined &&
			(mode === 'every-run' || (mode === 'once-per-chat' && !isChatSandboxApproved(chatId)));
		if (needsPrompt) {
			try {
				const choice = await waitOnUser(ctx, () => askApproval({ code, mode, chatId }, ctx.signal));
				if (choice === 'deny') {
					return toolResult(toolError('User denied code execution.'));
				}
				if (choice === 'allow_chat') {
					approveChatSandbox(chatId);
				}
			} catch (e) {
				return toolResult(toolError(`Approval prompt failed: ${errMessage(e)}`));
			}
		}
		// Pre-run lint pass — short-circuits on bug-class issues (undefined
		// names, control-flow misuse, mutable defaults, etc.) so the model
		// gets actionable feedback in microseconds instead of failing
		// mid-execution after side effects. Failures here are advisory:
		// if the ruff sidecar is missing the call returns [] and we run.
		const lintIssues = await lintSandboxCode(chatId, code);
		if (lintIssues.length > 0) {
			return {
				result: formatLintFailure(lintIssues),
				lintIssues
			};
		}
		try {
			const timeoutMs = Math.round((getSettings().sandboxTimeoutSeconds ?? 60) * 1000);
			const r = await runPython(chatId, code, {
				timeoutMs
			});
			return { result: formatSandboxResult(r), artifacts: r.artifactsList };
		} catch (e) {
			return toolResult(toolError(`Sandbox error: ${errMessage(e)}`));
		}
	}
});

registerTool({
	category: 'sandbox',
	schema: {
		type: 'function',
		function: {
			name: 'reset_python',
			description:
				'Wipe the Python sandbox for the current chat: deletes the files earlier runs left in its folder. Does not affect chat history.',
			parameters: { type: 'object', properties: {} }
		}
	},
	displayLabel: () => 'reset',
	async execute(_args, ctx) {
		const chatId = sandboxIdFor(ctx);
		if (!chatId) return toolResult(toolError(NO_CHAT));
		try {
			await resetSandbox(chatId);
			return toolResult('Python sandbox reset.');
		} catch (e) {
			return toolResult(toolError(`Reset failed: ${errMessage(e)}`));
		}
	}
});

/**
 * The packages an install_package call names. Core's own install_package
 * (`tools/native/python.rs`) also takes a `packages` list, and the window
 * labels those steps too.
 */
export function packagesNamed(args: Record<string, unknown>): string[] {
	const list = Array.isArray(args.packages) ? args.packages : [];
	return [args.package, ...list]
		.filter((p): p is string => typeof p === 'string')
		.map((p) => p.trim())
		.filter(Boolean);
}

registerTool({
	category: 'sandbox',
	schema: {
		type: 'function',
		function: {
			name: 'install_package',
			description:
				'Check that a Python package is installed in the sandbox, so run_python can import it. It does not install anything new: numpy, pandas, matplotlib, scipy, pillow, openpyxl, python-docx and requests are preinstalled.',
			parameters: {
				type: 'object',
				properties: {
					package: {
						type: 'string',
						description: "Package name, optionally with a version: 'pandas' or 'pandas==2.1.0'."
					}
				},
				required: ['package']
			}
		}
	},
	displayLabel: (args) => `install ${packagesNamed(args).join(', ') || 'a package'}`,
	async execute(args, ctx) {
		const pkg = args.package;
		if (typeof pkg !== 'string' || !pkg.trim()) {
			return toolResult(toolError('Missing or empty `package` argument'));
		}
		const chatId = sandboxIdFor(ctx);
		if (!chatId) return toolResult(toolError(NO_CHAT));
		try {
			const timeoutMs = Math.round((getSettings().sandboxTimeoutSeconds ?? 60) * 1000);
			const r = await installPackage(chatId, pkg, { timeoutMs });
			return toolResult(formatSandboxResult(r));
		} catch (e) {
			return toolResult(toolError(`Install failed: ${errMessage(e)}`));
		}
	}
});
