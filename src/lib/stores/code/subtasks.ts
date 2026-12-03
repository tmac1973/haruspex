import type { BackendOverride } from '#lib/api.ts';
import type { SearchStep } from '#lib/agent/loop.ts';
import { subtaskActive, type SubtaskState } from '#lib/code/subtask.ts';
import { storeStepImage, withStoredImage } from '#lib/code/stepImages.ts';
import { BackgroundSubtasks } from '#lib/code/backgroundSubtasks.ts';
import { sessionLabel } from '#lib/code/sessionList.ts';
import { createWriteGuard } from '#lib/code/folders.ts';
import type { CodeWriteGuard } from '#lib/agent/tools/types.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';

/** The write lease for a background subtask's apply: the running turn's, or one of its own. */
export function backgroundLeaseFor(host: CodeSessionHost): {
	guard: CodeWriteGuard;
	done: () => Promise<void>;
} {
	if (host.turnGuard) return { guard: host.turnGuard, done: async () => {} };
	const own = createWriteGuard({
		sessionId: host.id,
		root: host.root,
		wslDistro: host.wslDistro,
		title: () => host.title
	});
	const changed: string[] = [];
	return {
		guard: {
			acquire: () => own.acquire(),
			changed: (paths) => {
				changed.push(...paths);
				own.changed(paths);
			}
		},
		done: async () => {
			if (host.turnGuard) host.turnGuard.changed(changed);
			else await own.finish();
		}
	};
}

/** Put a subtask's card where its step is now (running turn or saved answer). */
export function updateSubtaskCardOn(host: CodeSessionHost, state: SubtaskState): void {
	const patch = (steps: SearchStep[]) =>
		steps.map((s) => (s.subtask?.id === state.id ? { ...s, subtask: state } : s));
	if (host.searchSteps.some((s) => s.subtask?.id === state.id)) {
		host.searchSteps = patch(host.searchSteps);
		return;
	}
	for (const [key, steps] of Object.entries(host.messageSteps)) {
		if (!steps.some((s) => s.subtask?.id === state.id)) continue;
		host.messageSteps = { ...host.messageSteps, [key]: patch(steps) };
		if (!subtaskActive(state) && !host.busy) void host.persist();
		return;
	}
}

/** Move a step's `data:` picture into the image cache and replace with its hash. */
export function keepStepImageOn(host: CodeSessionHost, dataUrl: string): void {
	if (!dataUrl.startsWith('data:')) return;
	void storeStepImage(dataUrl, host.id).then((hash) => {
		if (!hash || host.closed) return;
		const running = withStoredImage(host.searchSteps, dataUrl, hash);
		if (running) {
			host.searchSteps = running;
			return;
		}
		for (const [key, steps] of Object.entries(host.messageSteps)) {
			const next = withStoredImage(steps, dataUrl, hash);
			if (!next) continue;
			host.messageSteps = { ...host.messageSteps, [key]: next };
			if (!host.busy) void host.persist();
			return;
		}
	});
}

/** Background subtasks still running or waiting to, from their cards. */
export function runningBackgroundSubtasksOf(host: CodeSessionHost): SubtaskState[] {
	const steps = [...host.searchSteps, ...Object.values(host.messageSteps).flat()];
	return steps
		.map((s) => s.subtask)
		.filter((st): st is SubtaskState => !!st?.background && subtaskActive(st));
}

/** Construct the `BackgroundSubtasks` coordinator bound to `host`. */
export function createSessionBackgroundSubtasks(host: CodeSessionHost): BackgroundSubtasks {
	return new BackgroundSubtasks({
		place: () => ({
			sessionId: host.id,
			folder: host.root,
			wslDistro: host.wslDistro,
			backend: host.backend ? (host.snapshotPlain(host.backend) as BackendOverride) : null,
			effort: host.effort,
			requester: () => `Code · ${sessionLabel({ title: host.title, root: host.root })}`
		}),
		lease: () => backgroundLeaseFor(host),
		stops: host.subtaskStops,
		onState: (state) => updateSubtaskCardOn(host, state),
		onDone: (done) => {
			host.completedSubtasks = [...host.completedSubtasks, done];
			host.backgroundSubtaskCount = host.backgroundSubtasks.active;
			void host.flushWatchNotifications();
		},
		onUsage: (usage, own) => host.countCall(usage, true, own)
	});
}
