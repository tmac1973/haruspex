/**
 * What the Shell tab decides for a turn it sends `haruspex-core`: the tools
 * this window hosts for it and what they run with (`#lib/delegates/hostedTools.ts`).
 */
import type { ChatMessage } from '#lib/api.ts';
import { startHostedTurn, type HostedTurn } from '#lib/delegates/hostedTools.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import { getSettings } from '#lib/stores/settings.ts';

export interface ShellTurnHosting {
	/** The id core knows the turn's session by. */
	sessionId: string;
	messages: ChatMessage[];
	/** Full access is the registry's Shell code profile: codeMode with shellMode. */
	fullAccess: boolean;
	cwd: string | null;
	/** The terminal the tab is bound to, when it has one. */
	ptyId: number | null;
	/** The tab's name, read when an approval prompt opens. */
	name: () => string;
	/** Pictures attached to the message, as data URLs. */
	images: string[];
}

export function startShellHostedTurn(turn: ShellTurnHosting): HostedTurn {
	const vision = resolveBackendDescriptor().vision;
	return startHostedTurn(
		turn.sessionId,
		{
			messages: turn.messages,
			workingDir: null,
			shellMode: true,
			codeMode: turn.fullAccess,
			visionSupported: vision,
			interactive: true
		},
		{
			workingDir: null,
			shellMode: true,
			shellCwd: turn.cwd,
			shellSessionId: turn.ptyId,
			requester: turn.name,
			codeMode: turn.fullAccess,
			codeAutoApprove: getSettings().codeAutoApprove,
			interactive: true,
			visionSupported: vision,
			userImages: turn.images,
			deepResearch: false,
			filesWrittenThisTurn: new Set()
		}
	);
}
