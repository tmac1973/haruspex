import type { ChatMessage, Usage } from '#lib/api.ts';
import type { SteeringMessage } from '#lib/agent/loop.ts';
import { markStepDone, markStepProgress } from '#lib/agent/steps.ts';
import type { SubtaskSpec } from '#lib/code/subtaskRun.ts';
import type { SubtaskState } from '#lib/code/subtask.ts';
import { describeContextManaged } from '#lib/agent/contextBudget.ts';
import { touchesPr } from '#lib/code/pr.svelte.ts';
import { notifyAutoFix } from '#lib/code/prNotify.ts';
import { BG_TOOLS, type CodeSessionHost } from '#lib/stores/code/types.ts';
import { checkpointSession } from '#lib/stores/code/checkpoints.ts';
import { keepStepImageOn } from '#lib/stores/code/subtasks.ts';

export interface TurnTracking {
	admitted: boolean;
	pushed: boolean;
	toldWaiting: boolean;
	lastCallStats: { durationMs: number; completionTokens: number } | null;
}

function buildLifecycleCallbacks(
	host: CodeSessionHost,
	abort: AbortController,
	autoFix: boolean,
	tracking: TurnTracking
) {
	return {
		onCompacting: (active: boolean) => (host.compacting = active),
		onCompacted: (c: CodeSessionHost['compaction']) => {
			host.compaction = c;
			host.usage = null;
			host.contextNotice = null;
		},
		takeSteering: () => {
			const steers = host.steering;
			host.steering = [];
			return steers;
		},
		onSteering: (steers: SteeringMessage[]) => {
			const at = host.searchSteps.length;
			host.steeringDelivered = [
				...host.steeringDelivered,
				...steers.map((steer) => ({ steer, at }))
			];
		},
		onProject: (project: { root: string | null; agentsMd: CodeSessionHost['agentsMd'] }) => {
			host.projectRoot = project.root;
			host.agentsMd = project.agentsMd;
		},
		onTicket: (t: CodeSessionHost['ticket']) => {
			host.ticket = t;
			host.status = 'queued';
		},
		onAdmitted: () => {
			tracking.admitted = true;
			host.ticket = null;
			host.status = 'running';
			checkpointSession(host, []);
		},
		onCheckpoint: (added: ChatMessage[]) => checkpointSession(host, added),
		onPauseCheckpoint: (event: NonNullable<CodeSessionHost['pauseCheckpoint']>) =>
			host.checkpointGate.prompt(event, abort.signal),
		onApprovalWait: (waiting: boolean) => {
			if (!autoFix || !waiting || tracking.toldWaiting || !host.pr.row) return;
			tracking.toldWaiting = true;
			notifyAutoFix(host.pr.row, 'Auto-fix is waiting for your approval.');
		},
		onRequeue: (t: CodeSessionHost['ticket']) => {
			host.ticket = t;
			host.status = t ? 'queued' : 'running';
		}
	};
}

function buildToolAndUsageCallbacks(host: CodeSessionHost, tracking: TurnTracking) {
	return {
		...host.live.callbacks(),
		onCallStats: (stats: { durationMs: number; completionTokens: number }) =>
			(tracking.lastCallStats = stats),
		onUsage: (usage: Usage, contextSize: number) => {
			host.usage = {
				promptTokens: usage.prompt_tokens,
				completionTokens: usage.completion_tokens,
				contextSize
			};
			host.countCall(usage);
		},
		onSubtaskUsage: (usage: Usage, own?: boolean) => host.countCall(usage, true, own),
		onContextManaged: (info: Parameters<typeof describeContextManaged>[0]) => {
			if (info.kind === 'fit') host.contextNotice = describeContextManaged(info);
		},
		onToolStart: (call: Parameters<CodeSessionHost['live']['startStep']>[0], lead?: string) => {
			host.searchSteps = [...host.searchSteps, host.live.startStep(call, lead)];
		},
		onToolProgress: (
			call: Parameters<typeof markStepProgress>[1],
			status: Parameters<typeof markStepProgress>[2]
		) => {
			host.searchSteps = markStepProgress(host.searchSteps, call, status);
		},
		subtaskStops: host.subtaskStops,
		startBackgroundSubtask: (spec: SubtaskSpec, initial: SubtaskState) => {
			host.backgroundSubtasks.start(spec, initial);
			host.backgroundSubtaskCount = host.backgroundSubtasks.active;
		},
		onSubtaskUpdate: (call: { id: string }, subtask: SubtaskState) => {
			host.searchSteps = host.searchSteps.map((s) => (s.id === call.id ? { ...s, subtask } : s));
		},
		onToolEnd: (
			call: { id: string; name: string; arguments: Record<string, unknown> },
			res: string,
			thumb?: string,
			artifacts?: Parameters<typeof markStepDone>[4],
			fileDiff?: NonNullable<CodeSessionHost['searchSteps'][number]['fileDiff']>
		) => {
			host.searchSteps = markStepDone(host.searchSteps, call, res, thumb, artifacts);
			if (fileDiff) {
				host.searchSteps = host.searchSteps.map((s) => (s.id === call.id ? { ...s, fileDiff } : s));
			}
			if (BG_TOOLS.has(call.name)) void host.refreshBackground();
			if (touchesPr(call.name, call.arguments)) tracking.pushed = true;
			if (thumb) keepStepImageOn(host, thumb);
		}
	};
}

/** Build the complete `runCodeTurn` callback bundle for a single Code turn. */
export function buildTurnCallbacks(
	host: CodeSessionHost,
	abort: AbortController,
	autoFix: boolean,
	tracking: TurnTracking
) {
	return {
		...buildLifecycleCallbacks(host, abort, autoFix, tracking),
		...buildToolAndUsageCallbacks(host, tracking)
	};
}
