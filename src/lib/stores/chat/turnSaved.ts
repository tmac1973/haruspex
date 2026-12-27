/** Waiting for what a turn that has ended leaves in the database. */
import { rpc } from '#lib/ipc/rpc.ts';

/** How long another page has to save what a turn it stopped had written. */
const STOPPER_SAVES_MS = 1_000;

const later = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));

/**
 * Core saves a turn's answer just after it says that the turn has ended:
 * resolves once it has, or after a second.
 */
export async function answerSaved(conversationId: string, turnId: string): Promise<void> {
	for (let tries = 0; tries < 40; tries++) {
		const running = await rpc.chat_turn_running({ conversationId, turnId }).catch(() => false);
		if (!running) return;
		await later(25);
	}
}

/**
 * The page that stops a turn keeps the text it had written. Nothing says when
 * it has, so any other page that shows the turn gives it a moment.
 */
export const stopperSaved = (): Promise<void> => later(STOPPER_SAVES_MS);
