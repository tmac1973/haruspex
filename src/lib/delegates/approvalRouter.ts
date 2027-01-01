/**
 * Routes core `request_approval` and `request_checkpoint` interaction events
 * from `haruspex-core` to the appropriate Desktop Svelte approval modal.
 */

import type { CheckpointEvent } from '#lib/agent/turnTypes.ts';
import { promptSessionCheckpoint } from '#lib/agent/checkpointGate.ts';
import { askCameraUse, type CameraAction } from '#lib/stores/cameraApproval.svelte.ts';
import {
	approveSession,
	askCommandApproval,
	codeApprovalKey,
	isSessionApproved,
	SHELL_APPROVAL_KEY
} from '#lib/stores/codeCommandApproval.svelte.ts';
import type { PromptOrigin } from '#lib/stores/approvalQueue.svelte.ts';
import { askFileConflict } from '#lib/stores/fileConflict.svelte.ts';
import { editWorkdirFiles } from '#lib/stores/fileEditor.svelte.ts';
import {
	askMcpApproval,
	isAlwaysAllowed,
	rememberAlwaysAllow
} from '#lib/stores/mcpApproval.svelte.ts';
import {
	approveMemorySession,
	askMemoryApproval,
	isMemorySessionApproved
} from '#lib/stores/memoryApproval.svelte.ts';
import { askApproval as askSandboxApproval } from '#lib/stores/sandboxApproval.svelte.ts';
import { askScreenCapture } from '#lib/stores/screenCaptureApproval.svelte.ts';
import { askSkillApproval } from '#lib/stores/skillApproval.svelte.ts';
import type { MemoryCategory } from '#lib/agent/tools/memory.ts';
import type { RiskMatch } from '#lib/shell/riskyCommands.ts';
import { keepsRepoTrust, noteProjectSkill, trustApprovedAgentsMd } from '#lib/skills/project.ts';
import { hostedTurnContext } from '#lib/delegates/hostedTools.ts';

type ApprovalReply = 'approved' | 'approvedForChat' | { denied: { reason: string } };

function str(obj: Record<string, unknown>, key: string, fallback = ''): string {
	return typeof obj[key] === 'string' ? (obj[key] as string) : fallback;
}

function record(val: unknown): Record<string, unknown> {
	return val && typeof val === 'object' && !Array.isArray(val)
		? (val as Record<string, unknown>)
		: {};
}

/** The `origin` of a request, left out for a turn of this page's own. */
const from = (origin?: PromptOrigin) => (origin ? { origin } : {});

async function routeMcpApproval(
	payload: Record<string, unknown>,
	sessionId: string | null,
	signal?: AbortSignal,
	origin?: PromptOrigin
): Promise<ApprovalReply> {
	const inner = record(payload.payload);
	const serverId = str(inner, 'serverId', 'mcp');
	const serverLabel = str(inner, 'serverLabel', serverId);
	const toolName = str(inner, 'toolName', str(payload, 'title', 'tool'));
	const alwaysAsk = inner.alwaysAsk === true;
	if (!alwaysAsk && isAlwaysAllowed(serverId, toolName)) return 'approved';
	const choice = await askMcpApproval(
		{
			serverId,
			serverLabel,
			toolName,
			description: str(payload, 'detail') || null,
			annotations: null,
			args: record(inner.args),
			alwaysAsk,
			why: str(inner, 'why') || null,
			sessionId,
			...from(origin)
		},
		signal
	);
	if (choice === 'allow_always') {
		// Another window's older dialog may still offer it: this once, then.
		if (!alwaysAsk) rememberAlwaysAllow(serverId, toolName);
		return 'approved';
	}
	return choice === 'allow_once' ? 'approved' : { denied: { reason: 'User denied MCP tool' } };
}

/**
 * "Allow code execution?". Core remembers "Allow for this chat", for every
 * window and browser, and asks only when it needs an answer. So this always
 * asks, and says which button was pressed.
 */
async function routeSandboxApproval(
	payload: Record<string, unknown>,
	sessionId: string | null,
	signal?: AbortSignal,
	origin?: PromptOrigin
): Promise<ApprovalReply> {
	const inner = record(payload.payload);
	const mode = str(inner, 'mode') === 'every-run' ? 'every-run' : 'once-per-chat';
	const choice = await askSandboxApproval(
		{ code: str(inner, 'code', str(payload, 'detail')), mode, chatId: sessionId, ...from(origin) },
		signal
	);
	if (choice === 'allow_chat') return 'approvedForChat';
	return choice === 'allow_once' ? 'approved' : { denied: { reason: 'User denied Python run' } };
}

async function routeMemoryApproval(
	payload: Record<string, unknown>,
	sessionId: string | null,
	signal?: AbortSignal,
	origin?: PromptOrigin
): Promise<ApprovalReply> {
	if (isMemorySessionApproved(origin)) return 'approved';
	const inner = record(payload.payload);
	const cat = str(inner, 'category', 'fact') as MemoryCategory;
	const choice = await askMemoryApproval(
		{
			content: str(inner, 'content', str(payload, 'detail')),
			category: cat,
			chatId: sessionId,
			...from(origin)
		},
		signal
	);
	if (choice === 'allow_session') {
		approveMemorySession(origin);
		return 'approved';
	}
	return choice === 'allow_once' ? 'approved' : { denied: { reason: 'User denied memory write' } };
}

export async function routeCoreReviewEditor(
	payload: Record<string, unknown>,
	signal?: AbortSignal,
	origin?: PromptOrigin
): Promise<{ accepted: boolean; payload: Record<string, unknown> }> {
	const inner = record(payload.payload);
	// Files of a job's working folder, opened in the editor until the user
	// closes it (guided planning's "Edit here").
	if (str(payload, 'kind') === 'workdir_files') {
		const files = Array.isArray(inner.files)
			? inner.files.filter((f): f is string => typeof f === 'string')
			: [];
		const saved = await editWorkdirFiles(
			{ workdir: str(inner, 'workdir'), files, title: str(inner, 'title', 'Files') },
			signal
		);
		return { accepted: true, payload: { saved: saved.saved } };
	}
	let savedText = str(inner, 'text', str(payload, 'detail'));
	const res = await askSkillApproval(
		{
			kind: str(inner, 'kind') === 'agentsMd' ? 'agentsMd' : 'skill',
			update: Boolean(inner.update),
			name: str(inner, 'name', str(payload, 'title', 'skill')),
			dir: str(inner, 'dir'),
			project: Boolean(inner.project),
			text: savedText,
			current: typeof inner.current === 'string' ? inner.current : null,
			save: async (edited) => {
				savedText = edited;
			},
			sessionId: str(payload, 'session_id') || null,
			...from(origin)
		},
		signal
	);
	if (res.kind !== 'saved') return { accepted: false, payload: { reason: res.reason } };
	await trustWhatWasSaved(inner);
	return { accepted: true, payload: { text: savedText } };
}

/**
 * A project's instructions the user has just approved need no "Use this
 * repo's instructions?" on the next turn. `root` is the project, as core
 * found it; none for a skill of the user's own. A page of the desktop records
 * nothing: which repos are trusted is set on that computer (`keepsRepoTrust`).
 */
async function trustWhatWasSaved(saved: Record<string, unknown>): Promise<void> {
	const root = str(saved, 'root');
	if (!root || !keepsRepoTrust()) return;
	if (str(saved, 'kind') === 'agentsMd') await trustApprovedAgentsMd(root);
	else noteProjectSkill(root, str(saved, 'name'));
}

async function routeSkillApproval(
	payload: Record<string, unknown>,
	signal?: AbortSignal,
	origin?: PromptOrigin
): Promise<ApprovalReply> {
	const res = await routeCoreReviewEditor(payload, signal, origin);
	return res.accepted
		? 'approved'
		: { denied: { reason: str(res.payload, 'reason', 'User denied skill write') } };
}

/**
 * Ask the user what core's approval request asks. `signal` withdraws the
 * prompt: core aborts it when the turn that asked has stopped. `origin` is
 * set for a browser's turn, asked about in the desktop's window.
 */
export async function routeCoreApproval(
	payload: Record<string, unknown>,
	signal?: AbortSignal,
	origin?: PromptOrigin
): Promise<ApprovalReply> {
	const kind = str(payload, 'kind', 'command');
	const sessionId = str(payload, 'session_id') || null;
	if (kind === 'mcp') return routeMcpApproval(payload, sessionId, signal, origin);
	if (kind === 'sandbox') return routeSandboxApproval(payload, sessionId, signal, origin);
	if (kind === 'memory') return routeMemoryApproval(payload, sessionId, signal, origin);
	if (kind === 'skill') return routeSkillApproval(payload, signal, origin);
	if (kind === 'screen') {
		const inner = record(payload.payload);
		const target = str(inner, 'target') === 'window' ? 'window' : 'screen';
		const choice = await waitingOnUser(
			sessionId,
			askScreenCapture({ target, chatId: sessionId, sessionId, ...from(origin) }, signal)
		);
		return choice === 'allow' ? 'approved' : { denied: { reason: 'User denied screen capture' } };
	}
	if (kind === 'camera') {
		const inner = record(payload.payload);
		const cameras = Array.isArray(inner.cameras)
			? inner.cameras.filter((c): c is string => typeof c === 'string')
			: [str(inner, 'camera', 'Camera')];
		const action = (str(inner, 'action', 'snapshot') as CameraAction) || 'snapshot';
		const choice = await waitingOnUser(
			sessionId,
			askCameraUse({ cameras, action, chatId: sessionId, sessionId, ...from(origin) }, signal)
		);
		return choice === 'allow' ? 'approved' : { denied: { reason: 'User denied camera access' } };
	}
	return routeCommandApproval(payload, kind, sessionId, signal, origin);
}

/**
 * "Run this command?". "Allow for this session" is remembered here, per Code
 * session or for the Shell tab, as it was when the tools ran in this window.
 * It never covers a command core asks about every time (`alwaysAsk`): one
 * that reaches into Haruspex itself, or any command of a read-only session.
 */
async function routeCommandApproval(
	payload: Record<string, unknown>,
	kind: string,
	sessionId: string | null,
	signal?: AbortSignal,
	origin?: PromptOrigin
): Promise<ApprovalReply> {
	const reasons = commandReasons(payload);
	// Core says which commands are asked about every time: one that reaches
	// into Haruspex, and any command of a session that only reads.
	const alwaysAsk =
		record(payload.payload).alwaysAsk === true ||
		reasons.some((r) => r.label === OUTSIDE_THE_PROJECT);
	const key = kind === 'command' && sessionId ? codeApprovalKey(sessionId) : SHELL_APPROVAL_KEY;
	if (!alwaysAsk && isSessionApproved(key, origin)) return 'approved';
	const choice = await waitingOnUser(
		sessionId,
		askCommandApproval({
			command: str(payload, 'detail') || str(payload, 'title', 'Run command'),
			reasons,
			requester: requesterOf(sessionId, payload),
			sessionId,
			signal,
			sessionAllowed: !alwaysAsk,
			push: record(payload.payload).push === true,
			...from(origin)
		})
	);
	if (choice === 'deny') return { denied: { reason: 'User denied' } };
	if (choice === 'allow_session' && !alwaysAsk) approveSession(key, origin);
	return 'approved';
}

const OUTSIDE_THE_PROJECT = 'outside the project';
/** Core's words for a command that only its risk is asked about for. */
const RISKY = 'looks destructive or hard to undo';

/**
 * `asking`, while the turn this window started for `sessionId` hears that it
 * waits on the user (`ToolContext.onApprovalWait`): Auto-fix says so once.
 */
async function waitingOnUser<T>(sessionId: string | null, asking: Promise<T>): Promise<T> {
	const ctx = sessionId ? hostedTurnContext(sessionId) : undefined;
	ctx?.onApprovalWait?.(true);
	try {
		return await asking;
	} finally {
		ctx?.onApprovalWait?.(false);
	}
}

/**
 * Who is asking, as the dialog names them: the Code session or Shell tab
 * whose turn this window started (`beginHostedTurn`), and the subtask when
 * a writing subtask asks. Core's request names only the kind of thing it
 * asks about, so a turn this window did not start gets no name.
 */
export function requesterOf(
	sessionId: string | null,
	payload: Record<string, unknown> = {}
): string | null {
	const session = sessionId ? hostedTurnContext(sessionId)?.requester?.() || null : null;
	// A writing subtask's command is asked as its parent's, naming it.
	const subtask = str(record(payload.payload), 'subtask');
	return subtask ? `${session ?? 'Code'} · subtask "${subtask}"` : session;
}

/** Why core is asking about a command (`payload.reasons`), as the approval dialog lists them. */
export function commandReasons(request: Record<string, unknown>): RiskMatch[] {
	const reasons = record(request.payload).reasons;
	if (!Array.isArray(reasons)) return [];
	return reasons
		.filter((r): r is string => typeof r === 'string' && r.length > 0)
		.map((description) => ({
			label: description.includes("Haruspex's")
				? OUTSIDE_THE_PROJECT
				: description.startsWith('this session only reads')
					? 'read-only session'
					: description === RISKY
						? 'risky command'
						: description,
			description
		}));
}

export async function routeCoreCheckpoint(
	payload: Record<string, unknown>,
	signal?: AbortSignal
): Promise<Record<string, unknown>> {
	const sessionId = str(payload, 'sessionId') || str(payload, 'session_id');
	const kind = str(payload, 'kind');
	const stepsTaken = typeof payload.stepsTaken === 'number' ? payload.stepsTaken : 0;
	const event: CheckpointEvent =
		kind === 'stuck'
			? {
					kind: 'stuck',
					reason:
						(str(payload, 'reason', 'repeated_tool') as
							'repeated_tool' | 'ping_pong' | 'error_streak') || 'repeated_tool',
					detail: str(payload, 'detail', 'Agent appears stuck'),
					stepsTaken
				}
			: {
					kind: 'step_limit',
					stepsTaken,
					stepBudget: typeof payload.stepBudget === 'number' ? payload.stepBudget : stepsTaken,
					stepIncrement: typeof payload.stepIncrement === 'number' ? payload.stepIncrement : 10
				};
	const decision = await promptSessionCheckpoint(sessionId, event, signal);
	if (decision.action === 'wrap_up') return { action: 'wrap_up' };
	const pictures = decision.steering?.images ?? [];
	const said = {
		steering: decision.steering?.text?.trim() || undefined,
		...(pictures.length > 0 ? { images: pictures } : {})
	};
	if (decision.action === 'unlimited') return { action: 'unlimited', ...said };
	return { action: 'continue', extraSteps: decision.extraSteps, ...said };
}

/** "File already exists", for a chat's write. Core picks the name Keep both writes to. */
export async function routeCoreFileConflict(
	payload: Record<string, unknown>,
	signal?: AbortSignal,
	origin?: PromptOrigin
): Promise<'overwrite' | 'keepBoth' | 'keepExisting'> {
	const chatId = str(payload, 'session_id') || null;
	const choice = await askFileConflict(str(payload, 'path'), chatId, { signal, ...from(origin) });
	if (choice === 'overwrite') return 'overwrite';
	if (choice === 'counter') return 'keepBoth';
	return 'keepExisting';
}
