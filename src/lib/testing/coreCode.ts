/**
 * Code turns for store tests. A Code session's turn runs in `haruspex-core`;
 * the session starts it with `runLiveCoreCodeTurn` and commits the
 * `CodeTurnResult` it returns. These stand in for that call, so a test
 * scripts what core does: the steps it shows, the text it streams, the hooks
 * it calls as the turn goes (admitted, saved so far, usage), and what the
 * turn adds to the thread.
 *
 *   vi.mock('#lib/stores/code/coreDriver.ts', async (importOriginal) =>
 *     (await import('#lib/testing/coreCode.ts')).mockCoreCodeDriver(importOriginal)
 *   );
 *   const turns = vi.mocked(runLiveCoreCodeTurn);
 *   turns.mockImplementationOnce(answers('Found it.', { added: [call('c1', 'code_grep'), ...] }));
 */
import { vi } from 'vitest';
import type { ChatMessage } from '#lib/api.ts';
import {
	promptSessionCheckpoint,
	registerSessionCheckpointHandler
} from '#lib/agent/checkpointGate.ts';
import type { CheckpointDecision, CheckpointEvent } from '#lib/agent/turnTypes.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import { applyCoreToolStep, type CoreToolStepUpdate } from '#lib/stores/chat/coreDriver.ts';
import { compactBeforeCoreTurn } from '#lib/stores/code/coreCompaction.ts';
import type { CoreCodeTurnHooks, runLiveCoreCodeTurn } from '#lib/stores/code/coreDriver.ts';
import type { CodeTurnResult } from '#lib/stores/code/coreOutcome.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';
import { errMessage } from '#lib/utils/error.ts';

export { step } from '#lib/testing/coreChat.ts';

/** `runLiveCoreCodeTurn`'s shape, which every turn here has. */
export type CoreCodeTurnImpl = typeof runLiveCoreCodeTurn;

/**
 * For `vi.mock('#lib/stores/code/coreDriver.ts', ...)`: the real module, with
 * `runLiveCoreCodeTurn` a `vi.fn` that answers 'ok' unless a test says more.
 */
export async function mockCoreCodeDriver(importOriginal: <T = unknown>() => Promise<T>) {
	const real = await importOriginal<typeof import('#lib/stores/code/coreDriver.ts')>();
	return { ...real, runLiveCoreCodeTurn: vi.fn<CoreCodeTurnImpl>(answers('ok')) };
}

/** A running turn, as a script sees it. */
export interface CoreCodeTurn {
	host: CodeSessionHost;
	signal: AbortSignal;
	/** What the session had to tell the model before its message, if anything. */
	notice: string | null;
	hooks: CoreCodeTurnHooks;
	/** Core takes the turn (`onAdmitted`): the session saves its opening message. */
	admit(): void;
	/** Core streams `text` for the model call in flight. */
	stream(text: string): void;
	/** Core shows a step, running or done, as the real driver applies it. */
	step(update: CoreToolStepUpdate): void;
	/** Core asks the user at a checkpoint, through the session's registered handler. */
	askCheckpoint(event: CheckpointEvent): Promise<CheckpointDecision>;
}

/** What a script returns: the turn's result, or nothing for an empty complete one. */
export type TurnScript = (
	turn: CoreCodeTurn
) => CodeTurnResult | void | Promise<CodeTurnResult | void>;

/** A turn that ended on its own with `added`, then `text` as its answer. */
export function answer(text: string, more: Partial<CodeTurnResult> = {}): CodeTurnResult {
	const { added = [], ...rest } = more;
	return {
		outcome: 'complete',
		stopReason: 'complete',
		undeliveredSteering: [],
		...rest,
		added: [...added, { role: 'assistant', content: text }]
	};
}

/** A turn the user stopped, keeping `added`. */
export function stopped(added: ChatMessage[] = []): CodeTurnResult {
	return { outcome: 'aborted', added, stopReason: 'complete', undeliveredSteering: [] };
}

/** A turn that failed with `error`. */
export function failed(error: string): CodeTurnResult {
	return { outcome: 'error', error, added: [], stopReason: 'complete', undeliveredSteering: [] };
}

/** The model's call `id` to `name`. */
export function call(id: string, name: string, args: Record<string, unknown> = {}): ChatMessage {
	return {
		role: 'assistant',
		content: '',
		tool_calls: [{ id, type: 'function', function: { name, arguments: JSON.stringify(args) } }]
	};
}

/** The result of call `id`. */
export function toolResult(id: string, content: string): ChatMessage {
	return { role: 'tool', tool_call_id: id, content };
}

/**
 * A turn that runs `script`. Core takes it first unless `admitted` is false,
 * when the script calls `turn.admit()` itself (or never does: a turn stopped
 * before core took it). A script that throws ends the turn stopped when the
 * user stopped it, failed otherwise, as the real driver does.
 */
export function scripted(script: TurnScript, opts: { admitted?: boolean } = {}): CoreCodeTurnImpl {
	return async (host, signal, notice, hooks) => {
		const unregister = registerSessionCheckpointHandler(host.id, (event, withdrawn) =>
			host.checkpointGate.prompt(event, signal, withdrawn)
		);
		const turn: CoreCodeTurn = {
			host,
			signal,
			notice,
			hooks,
			admit: () => hooks.onAdmitted(),
			stream: (text) => (host.live.streamingContent = text),
			step: (update) => {
				host.live.streamingContent = '';
				host.searchSteps = applyCoreToolStep(host.searchSteps, update);
			},
			askCheckpoint: (event) => promptSessionCheckpoint(host.id, event)
		};
		try {
			if (opts.admitted !== false) turn.admit();
			return (await script(turn)) ?? answer('');
		} catch (e) {
			return signal.aborted ? stopped() : failed(errMessage(e));
		} finally {
			unregister();
		}
	};
}

/** A turn that answers `text` at once. */
export function answers(text: string, more: Partial<CodeTurnResult> = {}): CoreCodeTurnImpl {
	return scripted(() => answer(text, more));
}

/**
 * A turn that runs `before`, then waits for the test to `finish` it, or for
 * Stop, when it ends stopped keeping `stoppedWith`. `running` resolves once
 * it waits.
 */
export function heldTurn(
	opts: {
		admitted?: boolean;
		before?: (turn: CoreCodeTurn) => void | Promise<void>;
		stoppedWith?: ChatMessage[];
	} = {}
) {
	let release: (result: CodeTurnResult) => void = () => {};
	let started: (turn: CoreCodeTurn) => void = () => {};
	const running = new Promise<CoreCodeTurn>((resolve) => (started = resolve));
	const impl = scripted(async (turn) => {
		await opts.before?.(turn);
		return new Promise<CodeTurnResult>((resolve) => {
			release = resolve;
			const stop = () => resolve(stopped(opts.stoppedWith ?? []));
			if (turn.signal.aborted) stop();
			else turn.signal.addEventListener('abort', stop, { once: true });
			started(turn);
		});
	}, opts);
	return {
		impl,
		running,
		/** End the turn on its own, answering `text`. */
		finish: (text = 'done', more: Partial<CodeTurnResult> = {}) => release(answer(text, more))
	};
}

/**
 * `impl`, after summarising the session's older turns when due, as the real
 * driver does before it sends a turn (`compactBeforeCoreTurn`).
 */
export function compactsFirst(impl: CoreCodeTurnImpl): CoreCodeTurnImpl {
	return async (host, signal, notice, hooks, tracking) => {
		const backend = host.backend ? host.snapshotPlain(host.backend) : null;
		const thread = host.snapshotPlain(host.messages);
		const model = resolveBackendDescriptor(backend ?? undefined);
		try {
			await compactBeforeCoreTurn(host, thread, backend, model, signal, hooks);
		} catch {
			return stopped();
		}
		return impl(host, signal, notice, hooks, tracking);
	};
}
