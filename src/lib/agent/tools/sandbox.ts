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
				'Execute Python code in a persistent sandbox. Variables, imports, and installed packages persist across calls within the current chat. Top-level await is supported. The final expression value is returned alongside captured stdout/stderr. ' +
				'PACKAGE INSTALLS ARE AUTOMATIC — just import what you need; missing PyPI / Pyodide packages are installed transparently on first import. You do NOT need to call install_package first for normal usage. ' +
				'OUTPUT: ' +
				'(1) Text — stdout + final-expression repr. ' +
				'(2) Inline images — a matplotlib figure shows in chat as a PNG: call `plt.show()`, leave the Figure or Axes as the LAST EXPRESSION, or just leave it open — any figure still open when the run ends is shown. A figure you only `savefig` is shown too. Never put a markdown image link to a saved file in your reply — it will not display. ' +
				'(3) Inline interactive plots — plotly / bokeh / altair / folium figures render in the chat as an interactive HTML iframe (hover, pan, zoom). To show ONE figure, leave it as the LAST EXPRESSION (e.g. `import plotly.express as px; fig = px.scatter(...); fig`). To show SEVERAL, call `fig.show()` on each — every call renders its own inline plot. You do NOT need a working directory and you do NOT need to manage files: `fig.show()` and `fig.write_html(...)` both render inline. Never hand-write `<iframe>` or HTML markup in your reply to embed a chart — it will not render; produce the figure in run_python instead. ' +
				'(4) Inline DataFrames — a pandas DataFrame as the last expression renders as an HTML table. ' +
				'Your CODE must complete within the timeout (default 60s); there is no background-task pattern. Package installs do NOT count against that timeout — a first-time import that has to download is budgeted separately, so you can just import freely. Bundled offline (no install needed, no network): matplotlib, numpy, pandas, scipy, scikit-learn, sympy, pillow, beautifulsoup4, lxml, requests, plotly, plus fpdf2, python-pptx, xlsxwriter, bokeh, altair. Other PyPI packages are auto-installed on first import (one-time download, then cached).',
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
				timeoutMs,
				// Surface package installs on the running tool card so a slow
				// first import reads as progress rather than a hang. Bundled
				// wheels (plotly et al.) are a local unzip, not a download —
				// label them so they don't read as network fetches.
				onInstall: (pkg, phase) =>
					ctx.onProgress?.(
						phase === 'bundled' ? `Setting up bundled package ${pkg}…` : `Installing ${pkg}…`
					)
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
				'Wipe the Python sandbox for the current chat: clears all variables, imports, and installed packages. Use after a poisoned state (hung import, bad monkey-patch, irrecoverable error). Does not affect chat history.',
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
				'Install a Python package via micropip. NOTE: run_python auto-installs imports, so you usually do NOT need this — just import the package directly. Use this tool only if you need a specific version (`pandas==2.1.0`) or want to install a package without running any code yet. Pure-Python wheels from PyPI and pre-built Pyodide packages work. C-extension packages not pre-built for Pyodide will fail.',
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
