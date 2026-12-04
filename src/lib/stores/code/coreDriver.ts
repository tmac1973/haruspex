/**
 * A Code tab turn in `haruspex-core`: what the session sends (its message,
 * its earlier thread, what this window decides for the turn) and how the
 * streamed result lands back in the session.
 */

import type { SearchStep } from '#lib/agent/loop.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { registerSessionCheckpointHandler } from '#lib/agent/loop/checkpointGate.ts';
import {
	messageText,
	unansweredNotice,
	withNotice,
	type BackendOverride,
	type ChatMessage,
	type ToolDefinition
} from '#lib/api.ts';
import { modelThread } from '#lib/code/compaction.ts';
import type { SessionHelperConfig } from '#lib/code/db.ts';
import { startHostedTurn, type HostedTurn } from '#lib/delegates/hostedTools.ts';
import { helperPrompts, sessionHelpers } from '#lib/helpers/registry.ts';
import { applyCoreToolStep, awaitCoreTurn } from '#lib/stores/chat/coreDriver.ts';
import { imagesOf, type CodeSessionHost } from '#lib/stores/code/types.ts';
import { toTurnHistory } from '#lib/stores/coreHistory.ts';
import { getSettings } from '#lib/stores/settings.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import { shellProject } from '#lib/skills/project.ts';
import { errMessage } from '#lib/utils/error.ts';

function appendCoreCodeResult(
	host: {
		searchSteps?: SearchStep[];
		messageSteps?: Record<number, SearchStep[]>;
		messages: Array<{
			role: string;
			content: unknown;
			tool_calls?: unknown[];
			tool_call_id?: string;
		}>;
	},
	streamed: string
): void {
	const done = (host.searchSteps ?? []).filter((st) => st.status === 'done');
	const appended: Array<{
		role: string;
		content: unknown;
		tool_calls?: unknown[];
		tool_call_id?: string;
	}> = [];
	if (done.length > 0) {
		appended.push({
			role: 'assistant',
			content: '',
			tool_calls: done.map((st, idx) => ({
				id: st.id || `call_${idx}`,
				type: 'function',
				function: { name: st.toolName, arguments: '{}' }
			}))
		});
		for (let idx = 0; idx < done.length; idx++) {
			const st = done[idx];
			appended.push({
				role: 'tool',
				tool_call_id: st.id || `call_${idx}`,
				content: st.result ?? ''
			});
		}
	}
	if (streamed || appended.length > 0) {
		const finalIdx = host.messages.length + appended.length;
		if (done.length > 0 && host.messageSteps) {
			host.messageSteps[finalIdx] = done;
		}
		host.searchSteps = [];
		if (streamed) appended.push({ role: 'assistant', content: streamed });
		host.messages = [...host.messages, ...appended];
	}
}

/**
 * Whether core can run this session's turns. A WSL session cannot: core's
 * file tools and commands work on this computer's own paths, and the
 * session's folder is a path inside the distro.
 */
export function coreRunsCodeSession(host: Pick<CodeSessionHost, 'wslDistro'>): boolean {
	return !host.wslDistro;
}

/** The TOOLS lines of the session's helpers whose tools this turn is offered. */
function hostedHelperLines(host: CodeSessionHost, hosted: HostedTurn): string {
	const offered = new Set(
		(hosted.desktop?.hostedTools as ToolDefinition[] | undefined)?.map((t) => t.function.name)
	);
	const defs = sessionHelpers(host.helpers).filter((h) => h.tools.some((t) => offered.has(t)));
	return helperPrompts(defs, host.readOnly, host.helperConfig)
		.flatMap((h) => (h.prompt ? [h.prompt] : []))
		.join('\n');
}

/** What this window decides for the session's turn, and its hosted tools' context. */
function hostCodeTurn(
	host: CodeSessionHost,
	thread: ChatMessage[],
	backend: BackendOverride | null,
	vision: boolean,
	images: string[]
): HostedTurn {
	const helperConfig = host.helperConfig
		? (host.snapshotPlain(host.helperConfig) as SessionHelperConfig)
		: null;
	const session = {
		codeReadOnly: host.readOnly,
		codeRemote: host.remote,
		codeSessionId: host.id,
		codeHelperConfig: helperConfig,
		codeMcpServers: host.mcpServers ? [...host.mcpServers] : null
	};
	return startHostedTurn(
		host.id,
		{
			...session,
			messages: thread,
			workingDir: host.root,
			codeMode: true,
			shellMode: false,
			codeHelpers: host.helpers ? [...host.helpers] : null,
			visionSupported: vision,
			interactive: true,
			backend: backend ?? undefined
		},
		{
			...session,
			workingDir: host.root,
			codeMode: true,
			shellMode: false,
			codeWriteGuard: host.turnGuard ?? undefined,
			codeAutoApprove: getSettings().codeAutoApprove,
			codeEffort: host.effort,
			requester: () => host.title,
			interactive: true,
			visionSupported: vision,
			userImages: images,
			backend,
			deepResearch: false,
			filesWrittenThisTurn: new Set(),
			filesRewritableThisTurn: new Set()
		}
	);
}

/**
 * Run one Code turn in `haruspex-core`. `notice` is what the session has to
 * tell the model before its message (files changed under it, a new branch).
 */
export async function runLiveCoreCodeTurn(
	host: CodeSessionHost,
	signal: AbortSignal,
	notice: string | null
): Promise<void> {
	// Ask the user to trust any repo AGENTS.md / project skills before starting the turn.
	await shellProject(host.root).catch((e: unknown) => {
		console.warn('code: could not check whether the project is trusted:', errMessage(e));
	});
	if (signal.aborted) return;

	const stored = host.snapshotPlain(host.messages) as ChatMessage[];
	const notes = [unansweredNotice(stored), notice].filter((n): n is string => !!n).join('\n\n');
	const thread = notes ? withNotice(stored, notes) : stored;
	const opening = thread.at(-1);
	const earlier = modelThread({ messages: thread, compaction: host.compaction }).slice(0, -1);
	const s = getSettings();
	const backend = host.backend ? (host.snapshotPlain(host.backend) as BackendOverride) : null;
	const descriptor = resolveBackendDescriptor(backend ?? undefined);
	const images = opening ? imagesOf(opening) : [];
	const hosted = hostCodeTurn(host, thread, backend, descriptor.vision, images);
	const instructions = [s.codeCustomSystemPrompt?.trim(), hostedHelperLines(host, hosted)]
		.filter(Boolean)
		.join('\n\n');
	const unregisterCheckpoint = registerSessionCheckpointHandler(host.id, (event) =>
		host.checkpointGate.prompt(event, signal)
	);
	let streamed: string;
	try {
		streamed = await awaitCoreTurn({
			sessionId: host.id,
			signal,
			startTurn: async () => {
				const ack = await rpc.code_send_turn({
					req: {
						sessionId: host.id,
						repoRoot: host.root,
						content: opening ? messageText(opening.content) : '',
						images: images.length > 0 ? images : null,
						thinkingEnabled: s.thinkingEnabled ?? null,
						reasoningEffort: host.effort ?? s.reasoningEffort ?? null,
						history: toTurnHistory(earlier),
						readOnly: host.readOnly,
						customInstructions: instructions || null,
						maxIterations: s.codeMaxIterationsEnabled ? s.codeMaxIterations : null
					},
					desktop: hosted.desktop
				});
				return ack.turnId;
			},
			cancelTurn: () => rpc.code_cancel_turn({ sessionId: host.id }),
			onDelta: (full) => {
				host.live.streamingContent = full;
			},
			onToolStep: (step) => {
				host.searchSteps = applyCoreToolStep(host.searchSteps, step);
			},
			onUsage: (u) => {
				host.usage = {
					promptTokens: u.promptTokens,
					completionTokens: u.completionTokens,
					contextSize: descriptor.contextSize
				};
			}
		});
	} finally {
		unregisterCheckpoint();
		hosted.end();
	}
	appendCoreCodeResult(host, streamed);
}
