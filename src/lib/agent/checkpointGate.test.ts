import { describe, it, expect, vi } from 'vitest';
import type { CheckpointEvent } from '#lib/agent/turnTypes.ts';
import {
	CheckpointGate,
	promptSessionCheckpoint,
	registerSessionCheckpointHandler
} from './checkpointGate';

const STEP_EVENT: CheckpointEvent = {
	kind: 'step_limit',
	stepsTaken: 10,
	stepBudget: 10,
	stepIncrement: 10
};

describe('CheckpointGate', () => {
	it('sets event via onChange, resolves with decision, and clears onChange', async () => {
		const seen: (CheckpointEvent | null)[] = [];
		const gate = new CheckpointGate((e) => seen.push(e));

		const pending = gate.prompt(STEP_EVENT);
		expect(seen).toEqual([STEP_EVENT]);

		expect(gate.resolve({ action: 'continue' })).toBe(true);
		expect(gate.resolve({ action: 'wrap_up' })).toBe(false);
		expect(await pending).toEqual({ action: 'continue' });
		expect(seen).toEqual([STEP_EVENT, null]);
	});

	it('rejects immediately if signal is already aborted', async () => {
		const onChange = vi.fn();
		const gate = new CheckpointGate(onChange);
		const ctrl = new AbortController();
		ctrl.abort();

		await expect(gate.prompt(STEP_EVENT, ctrl.signal)).rejects.toMatchObject({
			name: 'AbortError'
		});
		expect(onChange).not.toHaveBeenCalled();
	});

	it('rejects and clears when signal aborts while waiting', async () => {
		const seen: (CheckpointEvent | null)[] = [];
		const gate = new CheckpointGate((e) => seen.push(e));
		const ctrl = new AbortController();

		const pending = gate.prompt(STEP_EVENT, ctrl.signal);
		ctrl.abort();

		await expect(pending).rejects.toMatchObject({ name: 'AbortError' });
		expect(seen).toEqual([STEP_EVENT, null]);
		expect(gate.resolve({ action: 'continue' })).toBe(false);
	});

	it('cancels a superseded prompt if prompt() is called again while pending', async () => {
		const gate = new CheckpointGate(() => {});
		const first = gate.prompt(STEP_EVENT);
		const secondEvent: CheckpointEvent = {
			kind: 'stuck',
			reason: 'repeated_tool',
			detail: 'repeated fs_read_text 3 times',
			stepsTaken: 5
		};
		const second = gate.prompt(secondEvent);

		await expect(first).rejects.toMatchObject({ name: 'AbortError' });
		gate.resolve({ action: 'wrap_up' });
		expect(await second).toEqual({ action: 'wrap_up' });
	});

	it('cancel() rejects pending prompt and is a no-op when idle', async () => {
		const gate = new CheckpointGate(() => {});
		gate.cancel();
		const pending = gate.prompt(STEP_EVENT);
		gate.cancel();
		await expect(pending).rejects.toMatchObject({ name: 'AbortError' });
	});

	it('comes down when either of its signals aborts', async () => {
		const seen: (CheckpointEvent | null)[] = [];
		const gate = new CheckpointGate((e) => seen.push(e));
		const turn = new AbortController();
		const withdrawn = new AbortController();
		const pending = gate.prompt(STEP_EVENT, turn.signal, withdrawn.signal);
		withdrawn.abort();
		await expect(pending).rejects.toMatchObject({ name: 'AbortError' });
		expect(seen).toEqual([STEP_EVENT, null]);
	});
});

describe('promptSessionCheckpoint', () => {
	it("takes the session's prompt down when core withdraws it", async () => {
		const seen: (CheckpointEvent | null)[] = [];
		const gate = new CheckpointGate((e) => seen.push(e));
		const turn = new AbortController();
		const unregister = registerSessionCheckpointHandler('s1', (event, withdrawn) =>
			gate.prompt(event, turn.signal, withdrawn)
		);
		const withdrawn = new AbortController();
		const pending = promptSessionCheckpoint('s1', STEP_EVENT, withdrawn.signal);
		withdrawn.abort();
		await expect(pending).rejects.toMatchObject({ name: 'AbortError' });
		expect(seen).toEqual([STEP_EVENT, null]);
		unregister();
	});
});
