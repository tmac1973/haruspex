import { vi } from 'vitest';

/** What a listener hears: the shape of Tauri's `Event`. */
export interface FakeEvent {
	event: string;
	id: number;
	payload: unknown;
}

/** One `listen` or `once` the code under test made. `live` turns false when
 *  it unlistens, or after a `once` has heard its event. */
export interface FakeListener {
	event: string;
	handler: (e: FakeEvent) => void;
	once: boolean;
	live: boolean;
}

const listeners: FakeListener[] = [];
let nextId = 1;

/**
 * A stand-in for `@tauri-apps/api/event`: `listen` and `once` record their
 * handlers and resolve to an unlisten function, and `emit` / `emitTo` do
 * nothing (they are `vi.fn`s, so a test can see what was emitted).
 *
 *   vi.mock('@tauri-apps/api/event', async () =>
 *     (await import('#lib/testing/event.ts')).mockTauriEvent()
 *   );
 *
 * A test fires an event at the code with `fireTauriEvent`, reads who is
 * listening with `tauriListeners`, and calls `resetTauriEvents` in its
 * `beforeEach` so one test's listeners don't hear the next one's events:
 *
 *   import { fireTauriEvent, resetTauriEvents } from '#lib/testing/event.ts';
 *   beforeEach(resetTauriEvents);
 *   fireTauriEvent('peer://status', { peerId: 'desk', connection: 'open' });
 */
export function mockTauriEvent() {
	const add =
		(once: boolean) =>
		async (event: string, handler: (e: FakeEvent) => void): Promise<() => void> => {
			const listener: FakeListener = { event, handler, once, live: true };
			listeners.push(listener);
			return () => {
				listener.live = false;
			};
		};
	return {
		listen: vi.fn(add(false)),
		once: vi.fn(add(true)),
		emit: vi.fn<(event: string, payload?: unknown) => Promise<void>>(async () => {}),
		emitTo: vi.fn<(target: unknown, event: string, payload?: unknown) => Promise<void>>(
			async () => {}
		)
	};
}

/** Call every live handler for `event` with `payload`, in the order they
 *  listened. Returns how many heard it. */
export function fireTauriEvent(event: string, payload?: unknown): number {
	const hearing = tauriListeners(event);
	for (const l of hearing) {
		if (l.once) l.live = false;
		l.handler({ event, id: nextId++, payload });
	}
	return hearing.length;
}

/** The live listeners, for `event` or for every event. */
export function tauriListeners(event?: string): FakeListener[] {
	return listeners.filter((l) => l.live && (event === undefined || l.event === event));
}

/** Every listener ever made, live or not, in order. For a test that checks
 *  what was unlistened. */
export function allTauriListeners(): readonly FakeListener[] {
	return listeners;
}

/** Forget every listener. */
export function resetTauriEvents(): void {
	listeners.length = 0;
}
