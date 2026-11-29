/**
 * How many Draft replies (`draftReply.ts`) are being written in this window.
 * Drives the Home tab's dot.
 */

let inFlight = $state(0);

export function draftStarted(): void {
	inFlight += 1;
}

export function draftFinished(): void {
	inFlight = Math.max(0, inFlight - 1);
}

/** Whether a Draft reply is being written. */
export function anyDraftInFlight(): boolean {
	return inFlight > 0;
}
