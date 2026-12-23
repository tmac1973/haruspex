import type { BackendOverride, ChatMessage } from '#lib/api.ts';
import type { SearchStep, SteeringMessage } from '#lib/agent/turnTypes.ts';
import { withInferenceSlot } from '#lib/agent/inferenceQueue.svelte.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import { compactCodeThread } from '#lib/code/compaction.ts';
import { markStepsStopped } from '#lib/agent/steps.ts';
import { saveCodeSession } from '#lib/code/db.ts';
import { encodeCodeSession, type CodeSessionState } from '#lib/code/session.ts';
import { forkPoint, type Prefill } from '#lib/code/fork.ts';
import { cutThread } from '#lib/code/rewind.ts';
import { ioRoot } from '#lib/code/paths.ts';
import {
	planRewind,
	rewindFiles,
	type RewindFile,
	type RewindReport
} from '#lib/code/checkpoints.ts';
import { logDebug } from '#lib/debugLog.ts';
import { errMessage } from '#lib/utils/error.ts';
import { mergeStored, turnHoldsThread } from '#lib/stores/code/sync.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';

/** Where a rewind at the message at `index` cuts, or why it can't. */
export function rewindAt(host: CodeSessionHost, index: number): number {
	if (host.busy) throw new Error('Wait for the turn to finish, then rewind.');
	if (host.readOnly) throw new Error('A read-only session can’t rewind; fork it instead.');
	const point = forkPoint(host.messages, index);
	if (!point) throw new Error('Only your messages and answers can be rewound to.');
	return point.at;
}

/** Plan what Rewind to here at `index` would cut and restore. */
export async function planSessionRewind(
	host: CodeSessionHost,
	index: number
): Promise<{ at: number; files: RewindFile[] }> {
	const at = rewindAt(host, index);
	return { at, files: await planRewind(host.id, at, ioRoot(host.root, host.wslDistro)) };
}

/** Cut the thread back to `index` in place, optionally restoring checkpointed files. */
export async function rewindSession(
	host: CodeSessionHost,
	index: number,
	opts: { restoreFiles: boolean; overwrite?: string[] }
): Promise<RewindReport & { prefill: Prefill | null }> {
	const at = rewindAt(host, index);
	const prefill = forkPoint(host.messages, index)?.prefill ?? null;
	host.rewinding = true;
	let report: RewindReport;
	try {
		report = await rewindFiles(
			host.id,
			at,
			ioRoot(host.root, host.wslDistro),
			opts.restoreFiles,
			opts.overwrite ?? []
		);
	} finally {
		host.rewinding = false;
		// No turn ran meanwhile to take what was sent: it goes back to the input.
		handBackSteering(host, host.steering);
		host.steering = [];
	}
	const cut = cutThread(host.snapshot(), at);
	host.messages = cut.messages;
	host.messageSteps = cut.messageSteps;
	host.messageStats = cut.messageStats;
	host.messageStops = cut.messageStops;
	host.messageHistorySent = cut.messageHistorySent;
	host.compaction = cut.compaction ?? null;
	host.fileNotes = host.fileNotes.filter((n) => n.at < at);
	host.usage = null;
	host.contextNotice = null;
	host.lastError = null;
	if (prefill) host.prefill = prefill;
	await host.persist();
	return { ...report, prefill };
}

/** Times a save is merged with another page's and tried again. */
const MERGE_TRIES = 3;

/**
 * Write `snap`, merged first with what another page saved since this one
 * last read or saved the thread.
 */
async function saveMerged(host: CodeSessionHost, snap: CodeSessionState): Promise<void> {
	let state = snap;
	for (let tries = 0; ; tries++) {
		const { version } = host.synced;
		const res = await saveCodeSession(
			host.id,
			encodeCodeSession(state),
			undefined,
			{ noticesSeenAt: host.noticesSince, agentBranch: host.branchSeenByAgent },
			version
		);
		if (res.saved) {
			if (res.updated_at >= host.synced.version) {
				host.synced = { version: res.updated_at, state };
			}
			return;
		}
		if (tries === MERGE_TRIES) throw new Error('Another window or browser keeps saving it.');
		// A running turn's progress waits for the save at its end.
		if (turnHoldsThread(host) || !(await mergeStored(host))) return;
		state = host.snapshot();
	}
}

/** Queue a thread save behind any in flight. */
export function enqueueSessionSave(
	host: CodeSessionHost,
	state: () => CodeSessionState | null
): Promise<void> {
	host.saving = host.saving.then(async () => {
		const snap = state();
		if (!snap) return;
		try {
			await saveMerged(host, snap);
			host.saveError = null;
		} catch (e) {
			host.saveError = errMessage(e);
			logDebug('code', 'save failed', { id: host.id, error: host.saveError });
		}
	});
	return host.saving;
}

/** Save the running turn's progress so an app closed mid-turn keeps it. */
export function checkpointSession(host: CodeSessionHost, added: ChatMessage[]): void {
	const queued = host.pendingCheckpoint !== null;
	host.pendingCheckpoint = added;
	if (queued) return;
	void enqueueSessionSave(host, () => {
		const partial = host.pendingCheckpoint;
		host.pendingCheckpoint = null;
		if (!partial) return null;
		const state = host.snapshot();
		state.messages = [...state.messages, ...host.snapshotPlain(partial)];
		const steps = host.snapshotPlain(host.searchSteps) as SearchStep[];
		if (partial.length > 0 && steps.length > 0) {
			state.messageSteps = {
				...state.messageSteps,
				[state.messages.length - 1]: markStepsStopped(steps)
			};
		}
		return state;
	});
}

function handBackSteering(host: CodeSessionHost, steers: SteeringMessage[]): void {
	for (const m of steers) {
		if (m.text) host.returnedSteering = [...host.returnedSteering, m.text];
		if (m.images?.length) host.returnedImages = [...host.returnedImages, ...m.images];
	}
}

/** `/compact`: summarise older turns immediately without a follow-up turn. */
export async function compactSessionNow(
	host: CodeSessionHost,
	instructions = ''
): Promise<'compacted' | 'nothing' | 'busy' | 'failed' | 'stopped'> {
	if (host.busy || host.closed) return 'busy';
	host.status = 'running';
	host.lastError = null;
	const abort = new AbortController();
	host.abortController = abort;
	const backend = host.backend ? (host.snapshotPlain(host.backend) as BackendOverride) : null;
	const contextSize = resolveBackendDescriptor(backend ?? undefined).contextSize;
	try {
		const next = await withInferenceSlot(
			{
				consumer: 'code',
				backend: backend ?? undefined,
				signal: abort.signal,
				onTicket: (t) => {
					host.ticket = t;
					host.status = 'queued';
				},
				onAdmitted: () => {
					host.ticket = null;
					host.status = 'running';
				}
			},
			async () => {
				host.compacting = true;
				try {
					return await compactCodeThread({
						messages: host.snapshotPlain(host.messages),
						compaction: host.compaction,
						backend,
						contextSize,
						signal: abort.signal,
						instructions
					});
				} finally {
					host.compacting = false;
				}
			}
		);
		if (!next) return 'nothing';
		host.compaction = next;
		host.usage = null;
		host.contextNotice = null;
		await host.persist();
		return 'compacted';
	} catch (e) {
		if (abort.signal.aborted) return 'stopped';
		host.lastError = `Couldn't summarise the older turns: ${errMessage(e)}`;
		logDebug('code', 'compaction failed', { id: host.id, error: errMessage(e) });
		return 'failed';
	} finally {
		host.abortController = null;
		host.ticket = null;
		host.status = 'idle';
		handBackSteering(host, host.steering);
		host.steering = [];
		queueMicrotask(() => void host.flushWatchNotifications());
	}
}
