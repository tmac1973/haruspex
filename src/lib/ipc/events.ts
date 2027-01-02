import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import type { SequencedEvent } from '#lib/ipc/gen/SequencedEvent.ts';
import { PAGE_ID } from '#lib/ipc/pageId.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';

export type CoreEventHandler = (envelope: SequencedEvent) => void;
export type ResyncHandler = (lastSeq: number) => void;

/**
 * Subscribe to the unified `haruspex-core` EventBus stream:
 * - On Desktop (Tauri): listens to `core-event` Tauri events.
 * - In Remote Browser: connects to `EventSource('/api/v1/events')` using the
 *   `HttpOnly` session cookie and triggers `onResync` on missed sequence frames.
 *
 * `onOpen` is called once events arrive here: a browser's stream says `ready`,
 * or `resync`, first.
 */
export async function subscribeCoreEvents(
	onEvent: CoreEventHandler,
	onResync?: ResyncHandler,
	onOpen?: () => void
): Promise<UnlistenFn> {
	if (isTauriRuntime()) {
		const unlisten = await listen<SequencedEvent>('core-event', (ev) => {
			const payload = ev.payload;
			if (isResyncEvent(payload.event)) {
				onResync?.(payload.seq);
				return;
			}
			onEvent(payload);
		});
		onOpen?.();
		return unlisten;
	}

	const source = new EventSource(`/api/v1/events?page=${PAGE_ID}`, { withCredentials: true });
	source.addEventListener('core-event', (ev: MessageEvent<string>) => {
		try {
			const parsed = JSON.parse(ev.data) as SequencedEvent;
			if (isResyncEvent(parsed.event)) {
				onResync?.(parsed.seq);
				return;
			}
			onEvent(parsed);
		} catch {
			// Ignore malformed SSE frames
		}
	});
	source.addEventListener('ready', () => onOpen?.());
	source.addEventListener('resync', (ev: MessageEvent<string>) => {
		onOpen?.();
		try {
			const parsed = JSON.parse(ev.data) as { lastSeq?: number };
			onResync?.(typeof parsed.lastSeq === 'number' ? parsed.lastSeq : 0);
		} catch {
			onResync?.(0);
		}
	});

	return () => {
		source.close();
	};
}

function isResyncEvent(event: CoreEvent): boolean {
	return (
		typeof event === 'object' &&
		event !== null &&
		'type' in event &&
		event.type === 'resyncRequired'
	);
}
