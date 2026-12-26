/**
 * MCP tools, registered at runtime.
 *
 * A server's tools are not known until it has been installed, started and
 * asked. They join the same registry `Map` as every built-in tool rather than
 * living in a parallel list, which is what keeps `coerceArgsToSchema` (absorbing
 * the stringified-JSON and wrong-typed arguments small models emit), the
 * nearest-name suggestion for hallucinated calls, and display labels all working
 * with no second implementation.
 *
 * # Naming
 *
 * `mcp__<serverId>__<toolName>`. Two servers exposing `search` must not
 * collide, and the prefix makes it obvious in the UI and in logs where a tool
 * came from. The server's own name is kept in the registration for display and
 * for the `tools/call` that actually goes out.
 *
 * # The MRTR loop lives here
 *
 * A modern server can answer a `tools/call` with a question instead of a
 * result. The question goes to `ToolContext.askUser`, or without one to this
 * window's question dialog, as `ask_user_question`'s does.
 *
 * Only a turn this window started runs its MCP tools here (`hostedTools.ts`).
 * Core runs them for any other turn, with its own loop (`tools/mcp.rs`).
 */

import { invoke } from '@tauri-apps/api/core';
import type { McpToolDescriptor } from '#lib/ipc/gen/McpToolDescriptor.ts';
import type { McpCallOutcome } from '#lib/ipc/gen/McpCallOutcome.ts';
import type { McpInputRequest } from '#lib/ipc/gen/McpInputRequest.ts';
import type { McpQuestionStep } from '#lib/ipc/gen/McpQuestionStep.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { coreAnswerText, coreQuestionRequest } from '#lib/delegates/userQuestionReply.ts';
import { registerTool, unregisterTool } from '#lib/agent/tools/registry.ts';
import {
	clearMcpDefaultTools,
	mcpToolName,
	setMcpDefaultTools
} from '#lib/agent/tools/_mcpNames.ts';
import {
	toolResult,
	toolError,
	type ToolContext,
	type ToolExecOutput
} from '#lib/agent/tools/types.ts';
import {
	askMcpApproval,
	isAlwaysAllowed,
	rememberAlwaysAllow,
	requiresApproval
} from '#lib/stores/mcpApproval.svelte.ts';
import {
	askUserQuestion,
	type UserAnswer,
	type UserQuestionRequest
} from '#lib/stores/userQuestion.svelte.ts';
import { MAX_PENDING_IMAGES } from '#lib/agent/tools/fs-read.ts';
import { waitOnUser } from '#lib/agent/tools/_helpers.ts';
import { capWithSpill } from '#lib/agent/tools/_ptyExec.ts';
import { saveScreenshot, takeScreenshotName } from '#lib/agent/tools/_playwrightShot.ts';
import {
	bringOutputs,
	discardSave,
	keepSave,
	relink,
	stageSave
} from '#lib/agent/tools/_playwrightSave.ts';
import { fileNavigationRefusal, isLocalNavigation } from '#lib/agent/tools/_playwrightNavigate.ts';
import {
	OVERSIZED_MESSAGE_MAX_TOKENS,
	TOKEN_BYTES_RATIO,
	TOOL_CUT_HINT
} from '#lib/agent/contextBudget.ts';
import { errMessage } from '#lib/utils/error.ts';

/**
 * Maximum MRTR round trips for one tool call.
 *
 * A server that keeps asking is a broken server, not an interactive one, and
 * each round is a modal in front of the user. Matches the default the Tier 1
 * SDKs use.
 */
export const MAX_MRTR_ROUNDS = 10;

/**
 * Most of one tool's text result handed back, as the shell's output is capped.
 *
 * The pre-send guard keeps no more than this of any message, so a result
 * under it reaches the model whole either way. Not the shell's 16 KB: a
 * Playwright page snapshot is often bigger, and cutting its middle loses the
 * element refs the model needs to click. Without a cap, a result that fit a
 * large window rode along in every later call of the turn.
 */
export const MCP_RESULT_MAX_BYTES = Math.floor(OVERSIZED_MESSAGE_MAX_TOKENS * TOKEN_BYTES_RATIO);

/**
 * Called when a tool call fails, with the server it failed on.
 *
 * A failed call is the strongest available signal that a companion application
 * has dropped, so the server store re-probes here and turns the model's next
 * error into a specific one. A hook rather than a direct import because the
 * store imports this module, and the dependency must not run both ways.
 */
type ToolFailureHook = (serverId: string) => void;
let onToolFailure: ToolFailureHook | null = null;

export function setToolFailureHook(hook: ToolFailureHook | null): void {
	onToolFailure = hook;
}

/** Registered MCP tool names, per server, so unregistering is exact. */
const registered = new Map<string, Set<string>>();

/** Everything the executor and the approval card need, per registered name. */
interface McpToolEntry {
	serverId: string;
	serverLabel: string;
	descriptor: McpToolDescriptor;
}

const entries = new Map<string, McpToolEntry>();

/**
 * Expose one server's tools to the model.
 *
 * Replaces any previous registration for the same server, so a reconnect that
 * discovers a changed tool list does not leave the old names callable.
 */
export function registerMcpTools(
	serverId: string,
	serverLabel: string,
	tools: McpToolDescriptor[],
	defaultTools: string[] = []
): void {
	unregisterMcpServer(serverId);
	setMcpDefaultTools(serverId, defaultTools);
	const names = new Set<string>();

	for (const descriptor of tools) {
		const name = mcpToolName(serverId, descriptor.name);
		names.add(name);
		entries.set(name, { serverId, serverLabel, descriptor });
		registerTool({
			schema: {
				type: 'function',
				function: {
					name,
					// The server label is appended to every description, not just a
					// missing one: the registered name carries a server *id*, so
					// without this the model has no way to tell which of its tools
					// belong to "GitHub".
					description: `${descriptor.description ?? descriptor.name} (via ${serverLabel})`,
					// The server's own schema, passed through untouched. Rewriting
					// it here would mean the model is told something different from
					// what the server will actually validate.
					parameters: (descriptor.inputSchema ?? { type: 'object' }) as Record<string, unknown>
				}
			},
			execute: (args, ctx) => executeMcpTool(name, args, ctx),
			displayLabel: () => `${descriptor.title ?? descriptor.name} · ${serverLabel}`,
			category: 'mcp',
			readOnly: descriptor.annotations?.readOnlyHint === true
		});
	}

	registered.set(serverId, names);
}

/** Withdraw one server's tools. Called when it stops, is disabled or removed. */
export function unregisterMcpServer(serverId: string): void {
	const names = registered.get(serverId);
	if (!names) return;
	for (const name of names) {
		unregisterTool(name);
		entries.delete(name);
	}
	registered.delete(serverId);
	clearMcpDefaultTools(serverId);
}

/** The descriptor behind a registered name, for the UI and the gate. */
export function mcpToolEntry(name: string): McpToolEntry | null {
	return entries.get(name) ?? null;
}

/** Every registered MCP tool name, for the budget and for tests. */
export function registeredMcpToolNames(): string[] {
	return [...entries.keys()].sort();
}

/** The servers that have tools registered, by id, sorted by label. */
export function registeredMcpServers(): { id: string; label: string }[] {
	const byId = new Map([...entries.values()].map((e) => [e.serverId, e.serverLabel]));
	return [...byId]
		.map(([id, label]) => ({ id, label }))
		.sort((a, b) => a.label.localeCompare(b.label));
}

/**
 * Run one MCP tool, including approval and any MRTR rounds.
 *
 * Every failure is a tool *result*, not an exception: the model can read a
 * denial or an error and choose something else, whereas a thrown error unwinds
 * the whole turn.
 */
async function executeMcpTool(
	name: string,
	args: Record<string, unknown>,
	ctx: ToolContext
): Promise<ToolExecOutput> {
	const entry = entries.get(name);
	if (!entry) {
		return toolResult(toolError(`${name} is no longer available; its server has stopped.`));
	}
	const { serverId, serverLabel, descriptor } = entry;
	const blocked = fileNavigationRefusal(descriptor, args);
	if (blocked) return toolResult(toolError(blocked));

	const approved = await resolveApproval(entry, args, ctx);
	if (!approved) {
		return toolResult(
			toolError(
				`The user declined to run ${descriptor.name} on ${serverLabel}. ` +
					`Do not retry it; continue without it or ask them what to do instead.`
			)
		);
	}

	// A named Playwright screenshot: sent unnamed, saved here (`_playwrightShot.ts`).
	const shot = takeScreenshotName(descriptor, args);
	// Another file Playwright saves by name: moved here (`_playwrightSave.ts`).
	const staged = shot ? null : await stageSave(serverId, descriptor, args);
	try {
		return await callRounds(entry, shot?.args ?? staged?.args ?? args, ctx, async (outcome) => {
			const rendered = await withImages(outcome, descriptor.name, ctx);
			const output = {
				...rendered,
				result: await bringOutputs(serverId, rendered.result, ctx)
			};
			if (staged) {
				const result = relink(output.result, staged.save);
				if (outcome.isError) return { ...output, result };
				return { ...output, result: `${result}\n${await keepSave(staged.save, ctx)}` };
			}
			if (!shot || outcome.isError) return output;
			const saved = await saveScreenshot(shot.filename, outcome.content, ctx);
			return { ...output, result: `${output.result}\n${saved}` };
		});
	} finally {
		if (staged) await discardSave(staged.save);
	}
}

/** The call's question rounds, until it completes; `done` renders the result. */
async function callRounds(
	entry: McpToolEntry,
	args: Record<string, unknown>,
	ctx: ToolContext,
	done: (outcome: Extract<McpCallOutcome, { type: 'complete' }>) => Promise<ToolExecOutput>
): Promise<ToolExecOutput> {
	const { serverId, descriptor } = entry;
	let inputResponses: Record<string, unknown> | null = null;
	let requestState: string | null = null;
	for (let round = 0; round < MAX_MRTR_ROUNDS; round++) {
		let outcome: McpCallOutcome;
		try {
			outcome = await invoke<McpCallOutcome>('mcp_call_tool', {
				id: serverId,
				name: descriptor.name,
				arguments: args,
				inputResponses,
				requestState,
				canAsk: canAsk(ctx)
			});
		} catch (e) {
			onToolFailure?.(serverId);
			return toolResult(toolError(`${descriptor.name} failed: ${errMessage(e)}`));
		}

		if (outcome.type === 'complete') {
			// A server may report failure as a finished call with `isError` set
			// (Godot's bridge does): that is a failure too, for re-probing.
			if (outcome.isError) onToolFailure?.(serverId);
			return done(outcome);
		}

		// The server asked something. Answering needs a person.
		const answers = await answerInputRequests(outcome.requests, entry, ctx);
		if (typeof answers === 'string') return toolResult(toolError(answers));
		inputResponses = answers;
		requestState = outcome.requestState;
	}

	return toolResult(
		toolError(
			`${descriptor.name} asked for input ${MAX_MRTR_ROUNDS} times without finishing. ` +
				`The server is misbehaving; do not retry it.`
		)
	);
}

/** True to run, false if the user said no. */
async function resolveApproval(
	entry: McpToolEntry,
	args: Record<string, unknown>,
	ctx: Pick<ToolContext, 'releaseSlot' | 'turnSessionId'>
): Promise<boolean> {
	const { serverId, serverLabel, descriptor } = entry;
	if (!requiresApproval(descriptor.annotations)) return true;
	if (isAlwaysAllowed(serverId, descriptor.name)) return true;
	// Opening a page on this computer (`_playwrightNavigate.ts`).
	if (isLocalNavigation(descriptor, args)) return true;

	const choice = await waitOnUser(ctx, () =>
		askMcpApproval({
			serverId,
			serverLabel,
			toolName: descriptor.name,
			description: descriptor.description,
			annotations: descriptor.annotations,
			args,
			sessionId: ctx.turnSessionId ?? null
		})
	);
	if (choice === 'allow_always') {
		rememberAlwaysAllow(serverId, descriptor.name);
		return true;
	}
	return choice === 'allow_once';
}

/** Somebody is there to answer a question. A server is told so with each call. */
const canAsk = (ctx: ToolContext): boolean => Boolean(ctx.askUser || ctx.interactive);

/**
 * Put the server's questions to the user, one at a time. Core reads the
 * server's form and says what to ask next (`tools/mcp/elicit.rs`).
 *
 * Returns the `inputResponses` map on success, or an error string to fail the
 * call with. A string rather than a throw, for the same reason as everywhere
 * else here: the model can act on a message.
 */
async function answerInputRequests(
	requests: McpInputRequest[],
	entry: McpToolEntry,
	ctx: ToolContext
): Promise<Record<string, unknown> | string> {
	// Fail safe rather than hang. A background or scheduled run has nobody to
	// answer, and blocking forever there is the failure `ask_user_question`
	// already refuses to have.
	if (!canAsk(ctx)) {
		return (
			`${entry.descriptor.name} needs to ask a question, but nobody is available to ` +
			`answer it in this context. Continue without this tool.`
		);
	}
	if (requests.length === 0) {
		return `${entry.descriptor.name} asked for input without saying what it needed.`;
	}

	const responses: Record<string, unknown> = {};
	for (const request of requests) {
		const answers: string[] = [];
		for (;;) {
			let step: McpQuestionStep;
			try {
				step = await rpc.mcp_question_next({ request, server: entry.serverLabel, answers });
			} catch (e) {
				// It asked for something that is no question, or that can't be shown.
				return `${entry.descriptor.name} ${errMessage(e)}`;
			}
			if (step.type === 'done') {
				responses[request.key] = step.response;
				break;
			}
			answers.push(coreAnswerText(await askForServer(coreQuestionRequest(step.question), ctx)));
		}
	}
	return responses;
}

/**
 * One question of a server's, to whoever answers this turn's. Closing it
 * stops the turn, as its dialog says: the AbortError has to unwind the call,
 * or the model would be told of an answer nobody gave.
 */
async function askForServer(question: UserQuestionRequest, ctx: ToolContext): Promise<UserAnswer> {
	const ask = ctx.askUser ?? askUserQuestion;
	const asker = ctx.codeSessionId
		? { sessionId: ctx.codeSessionId }
		: { chatId: ctx.turnSessionId };
	try {
		return await waitOnUser(ctx, () => ask({ ...question, ...asker }, ctx.signal));
	} catch (e) {
		if (!ctx.signal?.aborted) ctx.stopTurn?.();
		throw e;
	}
}

type CompleteOutcome = Extract<McpCallOutcome, { type: 'complete' }>;

/** An `image` block's picture as a data URL, or null for anything else. */
export function imageDataUrl(block: unknown): string | null {
	const b = block as { type?: unknown; data?: unknown; mimeType?: unknown };
	if (b.type !== 'image' || typeof b.data !== 'string' || !b.data) return null;
	const mime = typeof b.mimeType === 'string' ? b.mimeType : '';
	if (!/^image\/[\w.+-]+$/.test(mime)) return null;
	return `data:${mime};base64,${b.data}`;
}

/**
 * A completed call, with the images it returned handed to the model.
 *
 * Shaped like `capture_screen`: each picture joins `ctx.pendingImages`, so the
 * model sees it on its next request, and the first is the result's thumbnail,
 * so the user sees what was sent. Images count against the same per-turn
 * budget as a screenshot or an image read off disk. A model that can't read
 * images is told one was left out rather than sent it.
 */
async function withImages(
	outcome: CompleteOutcome,
	toolName: string,
	ctx: ToolContext
): Promise<ToolExecOutput> {
	let thumb: string | undefined;
	const describe = (dataUrl: string): string => {
		if (ctx.visionSupported === false) return "[image omitted: this model can't read images]";
		if (ctx.pendingImages.length >= MAX_PENDING_IMAGES) {
			return '[image omitted: too many images this turn; answer about the ones you have first]';
		}
		ctx.pendingImages.push({ path: `${toolName} image`, dataUrl });
		thumb ??= dataUrl;
		return '[image attached: it follows the tool results]';
	};
	const result = formatContent(outcome, toolName, describe);
	// The server's own error text is left whole: it is short, and every word
	// of it may be the reason. A spill file is named only where the model can
	// read it, which needs a working folder or Shell mode.
	const capped = outcome.isError
		? result
		: await capWithSpill(result, MCP_RESULT_MAX_BYTES, {
				hint: TOOL_CUT_HINT,
				spill: Boolean(ctx.workingDir) || ctx.shellMode
			});
	return toolResult(capped, thumb);
}

/**
 * Render a completed call for the model.
 *
 * MCP content is an array of typed blocks. Text is passed through; anything
 * else is named rather than dumped, so a screenshot-returning tool does not
 * flood the context with base64. An image is described by `describeImage`,
 * which is where `withImages` attaches it.
 */
export function formatContent(
	outcome: CompleteOutcome,
	toolName: string,
	describeImage?: (dataUrl: string) => string
): string {
	const parts: string[] = [];
	const content = Array.isArray(outcome.content) ? outcome.content : [];
	for (const block of content) {
		const typed = block as { type?: unknown; text?: unknown };
		const image = describeImage ? imageDataUrl(block) : null;
		if (typed.type === 'text' && typeof typed.text === 'string') {
			parts.push(typed.text);
		} else if (image && describeImage) {
			parts.push(describeImage(image));
		} else if (typeof typed.type === 'string') {
			parts.push(`[${typed.type} content omitted]`);
		}
	}
	if (outcome.structuredContent !== null && outcome.structuredContent !== undefined) {
		parts.push(JSON.stringify(outcome.structuredContent));
	}
	const body = parts.join('\n').trim();
	if (!body)
		return outcome.isError ? toolError(`${toolName} failed.`) : `${toolName} returned nothing.`;
	// The server's own failure flag, kept distinct from a transport failure:
	// the tool ran and reported a problem on its own terms.
	return outcome.isError ? toolError(body) : body;
}
