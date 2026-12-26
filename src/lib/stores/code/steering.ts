/** What becomes of the messages that a Code session's turn never took. */
import type { SteeringMessage } from '#lib/agent/turnTypes.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';

/** Put a message back in the input box. */
export function giveBack(host: CodeSessionHost, text: string, images: string[]): void {
	if (text) host.returnedSteering = [...host.returnedSteering, text];
	if (images.length) host.returnedImages = [...host.returnedImages, ...images];
}

export function handBack(host: CodeSessionHost, steers: SteeringMessage[]): void {
	for (const m of steers) giveBack(host, m.text, m.images ?? []);
}

/**
 * No turn took `left`. A typed message goes back to the input box, but a person
 * who is talking isn't there to send it again: what was said aloud is the next
 * message (`sendUnheard`). When the user stopped the turn, all of it goes back.
 */
export function leaveSteering(
	host: CodeSessionHost,
	left: SteeringMessage[],
	stopped = false
): void {
	const all = [...host.unheard, ...left];
	host.unheard = stopped ? [] : all.filter((m) => m.spoken);
	handBack(
		host,
		all.filter((m) => !host.unheard.includes(m))
	);
}
