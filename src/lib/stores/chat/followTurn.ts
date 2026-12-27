/**
 * Show a chat's turn that this page didn't send: the one it ran before it was
 * reloaded, or another device's. Its text streams, its steps show, its open
 * questions are asked, a message steers it and Stop stops it, as in the page
 * that sent it. Core saves the answer, so the chat is read again at the end.
 */
import { registerSessionCheckpointHandler } from '#lib/agent/checkpointGate.ts';
import type { AgentStopReason } from '#lib/agent/turnTypes.ts';
import { STOPPED_STEP_RESULT } from '#lib/code/commandResult.ts';
import type { ChatTurnLive } from '#lib/ipc/gen/ChatTurnLive.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import {
	agentStopReason,
	awaitCoreTurn,
	CoreTurnLostError
} from '#lib/stores/chat/coreTurnAwait.ts';
import { chatTurnView } from '#lib/stores/chat/coreTurnExec.ts';
import { loadConversationMessages } from '#lib/stores/chat/conversations.ts';
import { keepUnansweredSteps } from '#lib/stores/chat/messages.ts';
import type { Conversation } from '#lib/stores/chat/state.svelte.ts';
import { answerSaved, stopperSaved } from '#lib/stores/chat/turnSaved.ts';
import type { ChatRun } from '#lib/stores/chatRun.svelte.ts';
import { askOpenPrompts } from '#lib/stores/coreEventBridge.svelte.ts';

/** Read the chat as saved, though its turn still counts as running here. */
const readChat = (id: string) => loadConversationMessages(id, { fresh: true, running: true });

/** Follow the turn that runs in the chat until its answer is saved, and show that. */
export async function followCoreChatTurn(
	conversation: Conversation,
	run: ChatRun,
	signal: AbortSignal
): Promise<void> {
	const { id } = conversation;
	const view = chatTurnView(conversation, run);
	const unregisterCheckpoint = registerSessionCheckpointHandler(id, (event, withdrawn) =>
		run.awaitCheckpoint(event, signal, withdrawn)
	);
	let live: ChatTurnLive | null = null;
	let stop: AgentStopReason | null = null;
	let caughtUp = false;
	try {
		await awaitCoreTurn({
			sessionId: id,
			signal,
			startTurn: async () => {
				live = await rpc.chat_turn_live({ conversationId: id });
				// It has ended meanwhile.
				if (!live) throw new CoreTurnLostError();
				await readChat(id);
				return live.turnId;
			},
			tape: () => live,
			cancelTurn: () => rpc.chat_cancel_turn({ conversationId: id }),
			isRunning: (turnId) => rpc.chat_turn_running({ conversationId: id, turnId }),
			onDelta: () => {},
			onRound: (round) => (run.streamingContent = round.display),
			...view,
			// Those it took before are in the chat as it was read.
			onSteeringTaken: (count, messages) => {
				if (caughtUp) view.onSteeringTaken(count, messages);
			},
			onCaughtUp: () => {
				caughtUp = true;
				askOpenPrompts(live?.events ?? []);
			},
			onComplete: (reason) => (stop = agentStopReason(reason))
		});
	} catch (e) {
		if (!(e instanceof CoreTurnLostError)) {
			// With what the turn took in since, so what is kept of it comes after that.
			await readChat(id);
			throw e;
		}
	} finally {
		unregisterCheckpoint();
	}
	const { turnId = null } = (live as ChatTurnLive | null) ?? {};
	if (turnId) await answerSaved(id, turnId);
	await readChat(id);
	const last = conversation.messages.length - 1;
	if (conversation.messages[last]?.role === 'assistant') {
		if (stop) conversation.messageStops[last] = stop;
		conversation.searchSteps = [];
	} else if (turnId && !conversation.stale) {
		throw new Error('The model ended its turn without an answer.');
	}
}

/**
 * After another page stopped the turn, or something in core did. A page that
 * stops a turn keeps the text it had written, and the message may be followed
 * by that page's next one: show the chat as it saved it. When nobody has kept
 * anything, the steps stay on the message they answered.
 */
export async function takeStoppedElsewhere(conversation: Conversation): Promise<void> {
	const count = conversation.messages.length;
	await stopperSaved();
	await loadConversationMessages(conversation.id, { fresh: true });
	if (conversation.stale) return;
	if (conversation.messages.length === count) {
		await keepUnansweredSteps(conversation, STOPPED_STEP_RESULT);
	}
	conversation.searchSteps = [];
}
