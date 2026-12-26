import { describe, it, expect } from 'vitest';
import { ChatRun } from '#lib/stores/chatRun.svelte.ts';

describe('ChatRun', () => {
	it('begins a turn with a fresh stream and no error', () => {
		const run = new ChatRun();
		run.fail('boom', 3);
		run.streamingContent = 'old';

		run.begin(4);

		expect(run.generating).toBe(true);
		expect(run.busy).toBe(true);
		expect(run.streamingContent).toBe('');
		expect(run.errorMessage).toBeNull();
		expect(run.lastTurnFailed).toBe(false);
		expect(run.currentTurnId).toBe(4);
	});

	it("does not let a replaced turn's end clear the new turn", () => {
		const run = new ChatRun();
		const first = run.begin(1);
		run.cancel();
		const second = run.begin(2);
		run.streamingContent = 'new turn';

		run.end(first);
		expect(run.generating).toBe(true);
		expect(run.streamingContent).toBe('new turn');

		run.end(second);
		expect(run.generating).toBe(false);
		expect(run.busy).toBe(false);
	});

	it('cancelling a send queued for startup leaves it to retry', () => {
		const run = new ChatRun();
		run.queuedForStartup = true;

		run.cancel();

		expect(run.queuedForStartup).toBe(false);
		expect(run.lastTurnFailed).toBe(true);
		expect(run.errorMessage).toBe('Cancelled before the model started.');
	});

	it('queues steering and hands the loop all of it at once', () => {
		const run = new ChatRun();
		run.steer({ text: 'one' });
		run.steer({ text: 'two', images: ['data:a'] });

		expect(run.takeSteering()).toEqual([{ text: 'one' }, { text: 'two', images: ['data:a'] }]);
		expect(run.steering).toEqual([]);
	});

	it('moves steering the turn took from waiting to delivered, oldest first', () => {
		const run = new ChatRun();
		const signal = run.begin(1);
		const one = { text: 'one' };
		const two = { text: 'two' };
		const three = { text: 'three' };
		run.steer(one);
		run.steer(two);
		run.steer(three);
		run.unsteer(two);
		run.steeringTaken(1);

		expect(run.steeringDelivered).toEqual([one]);
		expect(run.steering).toEqual([three]);
		run.end(signal);
		expect(run.steeringDelivered).toEqual([]);
		expect(run.takeSteering()).toEqual([three]);
	});

	it('shows guidance given at a checkpoint as delivered, after what the turn took before', async () => {
		const run = new ChatRun();
		run.begin(1);
		run.steer({ text: 'one' });
		run.steeringTaken(1);
		const decision = run.awaitCheckpoint({ kind: 'step_limit' } as never);
		run.guide({ text: 'only the first page' });
		expect(await decision).toEqual({
			action: 'continue',
			steering: { text: 'only the first page' }
		});
		expect(run.steeringDelivered.map((m) => m.text)).toEqual(['one', 'only the first page']);
		expect(run.takeSteering()).toEqual([]);
	});

	it('hands undelivered steering back for the input box, once', () => {
		const run = new ChatRun();
		run.handBack([{ text: 'one' }, { text: '', images: ['data:a'] }]);

		expect(run.takeReturned()).toEqual({ text: ['one'], images: ['data:a'] });
		expect(run.takeReturned()).toEqual({ text: [], images: [] });
	});

	it('cancelling a running turn aborts it', () => {
		const run = new ChatRun();
		const signal = run.begin(1);

		run.cancel();

		expect(signal.aborted).toBe(true);
		expect(run.generating).toBe(false);
	});

	it('manages mid-turn checkpoint pause, resolve, cancel, and end cleanup', async () => {
		const run = new ChatRun();
		const signal = run.begin(1);
		const ev = { kind: 'step_limit' as const, stepsTaken: 15, stepBudget: 15, stepIncrement: 15 };

		const pending = run.awaitCheckpoint(ev, signal);
		expect(run.checkpoint).toEqual(ev);
		expect(run.resolveCheckpoint({ action: 'continue' })).toBe(true);
		expect(await pending).toEqual({ action: 'continue' });
		expect(run.checkpoint).toBeNull();

		// cancel() rejects active checkpoint and clears it.
		const pending2 = run.awaitCheckpoint(ev, signal);
		expect(run.checkpoint).toEqual(ev);
		run.cancel();
		await expect(pending2).rejects.toMatchObject({ name: 'AbortError' });
		expect(run.checkpoint).toBeNull();

		// end() clears any dangling checkpoint.
		const signal2 = run.begin(2);
		const pending3 = run.awaitCheckpoint(ev, signal2);
		run.end(signal2);
		await expect(pending3).rejects.toMatchObject({ name: 'AbortError' });
		expect(run.checkpoint).toBeNull();
	});
});
