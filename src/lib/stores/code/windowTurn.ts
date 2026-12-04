/**
 * A Code tab turn run in this window, by the TypeScript loop: what the
 * session hands `runCodeTurn`. A turn `haruspex-core` runs goes through
 * `coreDriver.ts` instead; both return the same `CodeTurnResult`.
 */
import type { BackendOverride } from '#lib/api.ts';
import type { SessionHelperConfig } from '#lib/code/db.ts';
import type { TurnWriteGuard } from '#lib/code/folders.ts';
import { runCodeTurn, type CodeTurnResult } from '#lib/code/runCodeTurn.ts';
import type { buildTurnCallbacks } from '#lib/stores/code/turnCallbacks.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';
import { resolveWorktreeSource } from '#lib/stores/code/worktrees.ts';

export async function runWindowCodeTurn(
	host: CodeSessionHost,
	guard: TurnWriteGuard,
	notice: string | null,
	signal: AbortSignal,
	callbacks: ReturnType<typeof buildTurnCallbacks>
): Promise<CodeTurnResult> {
	return runCodeTurn({
		sessionId: host.id,
		root: host.root,
		title: () => host.title,
		thread: host.snapshotPlain(host.messages),
		compaction: host.compaction,
		lastUsage: host.usage,
		backend: host.backend ? (host.snapshotPlain(host.backend) as BackendOverride) : null,
		effort: host.effort,
		helpers: host.helpers ? [...host.helpers] : null,
		helperConfig: host.helperConfig
			? (host.snapshotPlain(host.helperConfig) as SessionHelperConfig)
			: null,
		mcpServers: host.mcpServers ? [...host.mcpServers] : null,
		readOnly: host.readOnly,
		remote: host.remote,
		wslDistro: host.wslDistro,
		writeGuard: guard,
		worktree: host.worktree
			? { branch: host.git?.branch ?? null, source: await resolveWorktreeSource(host) }
			: undefined,
		notice,
		signal,
		...callbacks
	});
}
