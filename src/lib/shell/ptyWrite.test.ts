import { beforeEach, describe, expect, it, vi } from 'vitest';

const callRpc = vi.hoisted(() => vi.fn());
vi.mock('#lib/ipc/transport.ts', () => ({ callRpc }));

import { writeToPty } from '#lib/shell/ptyWrite.ts';

/** Every request, in the order they were sent, for the test to answer. */
let sent: { sessionId: number; data: string; ok: () => void; fail: (why: string) => void }[];

beforeEach(() => {
	sent = [];
	callRpc
		.mockReset()
		.mockImplementation(
			(_command: string, args: { sessionId: number; data: string }) =>
				new Promise<void>((resolve, reject) =>
					sent.push({ ...args, ok: resolve, fail: (why) => reject(new Error(why)) })
				)
		);
});

const typed = () => sent.map((s) => s.data);

describe('writeToPty', () => {
	it('sends what is typed meanwhile together, once the write before it is answered', async () => {
		const first = writeToPty(1, 's');
		expect(typed()).toEqual(['s']);
		const rest = [...'cratch'].map((key) => writeToPty(1, key));
		expect(typed()).toEqual(['s']);

		sent[0].ok();
		await first;
		await vi.waitFor(() => expect(typed()).toEqual(['s', 'cratch']));
		// Typed while the second is on its way: it waits for that one in turn.
		const late = writeToPty(1, '\r');
		expect(typed()).toEqual(['s', 'cratch']);
		sent[1].ok();
		await Promise.all(rest);
		await vi.waitFor(() => expect(typed()).toEqual(['s', 'cratch', '\r']));
		sent[2].ok();
		await late;

		// Nothing on its way: the next goes at once.
		const next = writeToPty(1, 'x');
		expect(typed()).toEqual(['s', 'cratch', '\r', 'x']);
		sent[3].ok();
		await next;
	});

	it("doesn't hold one terminal up for another", async () => {
		const one = writeToPty(1, 'a');
		const two = writeToPty(2, 'b');
		expect(typed()).toEqual(['a', 'b']);
		sent.forEach((s) => s.ok());
		await Promise.all([one, two]);
	});

	it('tells the caller whose write failed, and sends the next', async () => {
		const lost = writeToPty(1, 'a');
		const after = writeToPty(1, 'b');
		sent[0].fail('shell session not found');
		await expect(lost).rejects.toThrow('shell session not found');
		await vi.waitFor(() => expect(typed()).toEqual(['a', 'b']));
		sent[1].ok();
		await expect(after).resolves.toBeUndefined();
	});
});
