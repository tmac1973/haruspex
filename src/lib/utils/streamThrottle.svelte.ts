import { onDestroy, untrack } from 'svelte';

/**
 * Throttle interval for re-parsing accumulated streaming markdown.
 *
 * Re-parsing the full stream buffer on every chunk is O(N) in content length
 * at 10–30 chunks/s. Flushing at most once per window keeps the UI responsive:
 * the first chunk renders immediately, subsequent chunks coalesce into one
 * render per window, and end-of-stream (`''`) clears immediately so the
 * committed message takes over without a stale frame.
 */
export const STREAM_RENDER_MS = 150;

export interface StreamThrottleOptions {
	intervalMs?: number;
	onFlush?: (value: string) => void;
	onReset?: () => void;
}

export interface StreamThrottle {
	readonly value: string;
}

/**
 * Create a throttled mirror of a reactive streaming string. Must be called
 * during component initialization so its `$effect` and `onDestroy` bind to the
 * component lifecycle.
 */
export function createStreamThrottle(
	getCurrent: () => string,
	options: StreamThrottleOptions = {}
): StreamThrottle {
	const intervalMs = options.intervalMs ?? STREAM_RENDER_MS;
	let value = $state('');
	let timer: ReturnType<typeof setTimeout> | null = null;

	function clearTimer(): void {
		if (timer !== null) {
			clearTimeout(timer);
			timer = null;
		}
	}

	$effect(() => {
		// Track the raw stream reactively; everything else is untracked so the
		// timer isn't torn down on every incoming chunk.
		const current = getCurrent();
		untrack(() => {
			if (!current) {
				value = '';
				options.onReset?.();
				clearTimer();
			} else if (!value) {
				value = current;
				options.onFlush?.(current);
			} else if (timer === null) {
				timer = setTimeout(() => {
					const flushed = untrack(getCurrent);
					value = flushed;
					options.onFlush?.(flushed);
					timer = null;
				}, intervalMs);
			}
		});
	});

	onDestroy(clearTimer);

	return {
		get value() {
			return value;
		}
	};
}
