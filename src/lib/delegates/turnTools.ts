/**
 * What the registry's filters read of a turn, for the tools this window hosts
 * for a `haruspex-core` turn (`#lib/delegates/hostedTools.ts`).
 */

import type { ToolSchemaOpts } from '#lib/agent/tools/registry.ts';
import type { BackendOverride, ChatMessage } from '#lib/api.ts';
import type { SessionHelperConfig } from '#lib/code/db.ts';
import type { FeedbackTurn } from '#lib/harnessFeedback/report.ts';

/** What deciding a turn's tools reads of its options. */
export interface TurnToolsInput {
	messages: ChatMessage[];
	workingDir?: string | null;
	deepResearch?: boolean;
	visionSupported?: boolean;
	shellMode?: boolean;
	codeMode?: boolean;
	codeReadOnly?: boolean;
	codeRemote?: boolean;
	interactive?: boolean;
	toolAllowlist?: Iterable<string>;
	forceFinalTool?: string;
	feedback?: FeedbackTurn;
	codeSessionId?: string;
	codeHelpers?: string[] | null;
	codeHelperConfig?: SessionHelperConfig | null;
	codeMcpServers?: string[] | null;
	conversationId?: string;
	keepFamilies?: readonly string[];
	backend?: BackendOverride;
}

/**
 * What the registry's filters read of a turn: the same answer for the turn's
 * own tool list and for the tools this window hosts for a `haruspex-core`
 * turn (`#lib/delegates/hostedTools.ts`).
 */
export function turnSchemaOpts(options: TurnToolsInput): ToolSchemaOpts {
	const workingDir = options.workingDir ?? null;
	return {
		hasWorkingDir: workingDir !== null,
		deepResearch: options.deepResearch ?? false,
		visionSupported: options.visionSupported ?? true,
		shellMode: options.shellMode ?? false,
		codeMode: options.codeMode ?? false,
		codeReadOnly: options.codeReadOnly ?? false,
		codeRemote: options.codeRemote ?? false,
		codeHelpers: options.codeHelpers,
		codeHelperConfig: options.codeHelperConfig,
		codeMcpServers: options.codeMcpServers,
		interactive: options.interactive ?? false,
		// The forced final tool is always offered. A stage once listed its
		// read tools but not its submit tool: the model, correctly, never
		// called a tool it was not given, and the forced call then named a
		// tool missing from the request, which vLLM refuses with a 400 — so
		// the turn ended empty and a chain lost its art.
		toolAllowlist:
			options.toolAllowlist && options.forceFinalTool
				? [...options.toolAllowlist, options.forceFinalTool]
				: options.toolAllowlist,
		harnessFeedback: options.feedback !== undefined,
		backend: options.backend,
		taskOwner: options.codeSessionId
			? `code:${options.codeSessionId}`
			: options.conversationId
				? `chat:${options.conversationId}`
				: undefined
	};
}
