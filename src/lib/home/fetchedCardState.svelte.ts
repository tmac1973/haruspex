/**
 * Reactive per-card status for fetched Home cards (last error, skip notice,
 * in-flight flag). Kept in its own leaf module so the card Svelte components
 * can read status without creating a cycle through `cardTypes.ts` and
 * `fetchedCards.svelte.ts`.
 */

/** Why each card's last fetch failed, by card id; not kept across restarts. */
const errors = $state<Record<string, string>>({});
/** Why each card's last fetch was skipped (its source isn't ready), by card id. */
const notices = $state<Record<string, string>>({});
/** Cards with a fetch going. */
const busy = $state<Record<string, boolean>>({});

export function getCardError(id: string): string | null {
	return errors[id] ?? null;
}

export function isRefreshing(id: string): boolean {
	return busy[id] === true;
}

/** What the card says over its last result when its source isn't ready ("Start GitHub in …"). */
export function getCardNotice(id: string): string | null {
	return notices[id] ?? null;
}

export function setCardError(id: string, message: string): void {
	errors[id] = message;
}

export function clearCardError(id: string): void {
	delete errors[id];
}

export function setCardNotice(id: string, message: string): void {
	notices[id] = message;
}

export function clearCardNotice(id: string): void {
	delete notices[id];
}

export function setCardBusy(id: string, active: boolean): void {
	if (active) busy[id] = true;
	else delete busy[id];
}

export function resetFetchedCardState(): void {
	for (const id of Object.keys(errors)) delete errors[id];
	for (const id of Object.keys(notices)) delete notices[id];
	for (const id of Object.keys(busy)) delete busy[id];
}
