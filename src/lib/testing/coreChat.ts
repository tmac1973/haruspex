/**
 * Chat turns for store tests. A chat turn runs in `haruspex-core`; the window
 * starts it with `runLiveCoreChatTurn` and hears it stream back. These stand
 * in for that call, so a test scripts what core does: the text it streams,
 * the tool steps it shows, the answer it saves.
 */
import { vi } from 'vitest';
import type { CoreToolStepUpdate, runLiveCoreChatTurn } from '#lib/stores/chat/coreDriver.ts';

export type CoreChatTurnArgs = Parameters<typeof runLiveCoreChatTurn>[0];

/**
 * For `vi.mock('#lib/stores/chat/coreDriver.ts', ...)`: the real module, with
 * `runLiveCoreChatTurn` a `vi.fn` that answers 'ok' unless a test says more.
 */
export async function mockCoreChatDriver(importOriginal: <T = unknown>() => Promise<T>) {
	const real = await importOriginal<typeof import('#lib/stores/chat/coreDriver.ts')>();
	return { ...real, runLiveCoreChatTurn: vi.fn(answers('ok')) };
}

/** A step core shows, done; `running` shows it starting first. */
export function step(
	stepId: string,
	toolName: string,
	detail: string | null = null,
	label: string | null = null
): CoreToolStepUpdate {
	return { stepId, toolName, status: 'done', label, detail };
}

/** A turn that shows `steps` (each running, then done), streams `text` and answers it. */
export function answers(text: string, steps: CoreToolStepUpdate[] = []) {
	return async (args: CoreChatTurnArgs): Promise<string> => {
		for (const s of steps) {
			args.onToolStep?.({ ...s, status: 'running', detail: null });
			args.onToolStep?.(s);
		}
		if (text) args.onDelta(text);
		return text;
	};
}

/** A turn that waits for the test to finish it (or for Stop), returning its controls. */
export function heldTurn() {
	let release: (text: string) => void = () => {};
	let fail: (e: unknown) => void = () => {};
	let args: CoreChatTurnArgs | null = null;
	const started = vi.fn();
	const impl = (a: CoreChatTurnArgs) =>
		new Promise<string>((resolve, reject) => {
			args = a;
			started(a);
			release = (text) => {
				if (text) a.onDelta(text);
				resolve(text);
			};
			fail = reject;
			a.signal.addEventListener('abort', () => reject(new DOMException('Aborted', 'AbortError')));
		});
	return {
		impl,
		started,
		get args() {
			return args;
		},
		finish: (text: string) => release(text),
		fail: (e: unknown) => fail(e)
	};
}
