import { describe, it, expect, vi, afterEach } from 'vitest';
import { nextTask as settle } from '#lib/testing/flush.ts';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

import type { Prompt } from '#lib/engine/types.ts';
import { hookPromptSource } from '#lib/peers/promptBridge.svelte.ts';
import { getPendingConflict, resolveConflict } from '#lib/stores/fileConflict.svelte.ts';
import { followWindowEvents, readEvents, WindowPrompts } from './windowPrompts.ts';

const conflict = (id = 'main:1'): Prompt => ({
	promptId: id,
	kind: 'file-conflict',
	sessionId: null,
	chatId: 'c1',
	answerable: true,
	requester: null,
	detail: { path: 'meadow-sun-klein.png', choices: ['overwrite', 'counter', 'cancel'] }
});

/** A `fetch` that answers `/api/v1/op` from `list`, and records each operation sent. */
function fakeServer(list: Prompt[] = []) {
	const ops: Record<string, unknown>[] = [];
	const fetcher = vi.fn(async (url: string, init?: RequestInit) => {
		if (url === '/api/v1/op') {
			const op = JSON.parse(String(init?.body)) as Record<string, unknown>;
			ops.push(op);
			const value = op.type === 'prompts.list' ? list : null;
			return new Response(JSON.stringify({ value }), { status: 200 });
		}
		return new Response('', { status: 404 });
	}) as unknown as typeof fetch;
	return { fetcher, ops };
}

function streamOf(...frames: string[]): Response {
	const body = new ReadableStream<Uint8Array>({
		start(c) {
			for (const f of frames) c.enqueue(new TextEncoder().encode(f));
			c.close();
		}
	});
	return new Response(body, { status: 200 });
}

const unhooks: (() => void)[] = [];
afterEach(() => {
	unhooks.splice(0).forEach((u) => u());
	if (getPendingConflict()) resolveConflict('cancel');
});

function bridged(client: WindowPrompts) {
	unhooks.push(
		hookPromptSource(
			{ id: 'window', name: 'the desktop app', client },
			{ notify: () => {}, focused: () => true }
		)
	);
}

describe('window prompts in a browser', () => {
	it("opens the window's file-conflict question here, and sends the answer back", async () => {
		const server = fakeServer();
		const client = new WindowPrompts(server.fetcher);
		bridged(client);

		client.event({ type: 'prompt', prompt: conflict(), window: 'main' });
		await settle();
		expect(getPendingConflict()).toMatchObject({
			path: 'meadow-sun-klein.png',
			origin: { peerId: 'window', name: 'the desktop app' }
		});

		resolveConflict('counter');
		await settle();
		expect(server.ops).toContainEqual({
			type: 'prompts.answer',
			promptId: 'main:1',
			answer: { kind: 'file-conflict', choice: 'counter' }
		});
	});

	it('closes the dialog when the window answered first, and sends nothing', async () => {
		const server = fakeServer();
		const client = new WindowPrompts(server.fetcher);
		bridged(client);

		client.event({ type: 'prompt', prompt: conflict() });
		await settle();
		expect(getPendingConflict()).not.toBeNull();

		client.event({ type: 'prompt-cleared', promptId: 'main:1' });
		await settle();
		expect(getPendingConflict()).toBeNull();
		expect(server.ops.filter((o) => o.type === 'prompts.answer')).toEqual([]);
	});

	it('on connecting, opens what the window was already asking', async () => {
		const server = fakeServer([conflict('main:7')]);
		const client = new WindowPrompts(server.fetcher);
		bridged(client);

		client.event({ type: 'ready' });
		await settle();
		expect(server.ops).toContainEqual({ type: 'prompts.list' });
		expect(getPendingConflict()?.path).toBe('meadow-sun-klein.png');
	});

	it('reads each data frame of the stream, across chunk boundaries', async () => {
		const seen: Record<string, unknown>[] = [];
		await readEvents(
			streamOf('data: {"type":"ready"}\n\n: keep-alive\n\ndata: {"type":"prom', 'pt-cleared"}\n\n'),
			(e) => seen.push(e)
		);
		expect(seen).toEqual([{ type: 'ready' }, { type: 'prompt-cleared' }]);
	});

	it('stops following when the server has no window stream', async () => {
		const server = fakeServer();
		const wait = vi.fn(async () => {});
		await followWindowEvents(
			new WindowPrompts(server.fetcher),
			new AbortController().signal,
			server.fetcher,
			wait
		);
		expect(wait).not.toHaveBeenCalled();
	});

	it('follows the stream again after it drops', async () => {
		const abort = new AbortController();
		let calls = 0;
		const fetcher = vi.fn(async () => {
			calls += 1;
			if (calls === 2) abort.abort();
			return streamOf('data: {"type":"prompt-cleared","promptId":"x"}\n\n');
		}) as unknown as typeof fetch;
		const wait = vi.fn(async () => {});
		await followWindowEvents(new WindowPrompts(fetcher), abort.signal, fetcher, wait);
		expect(calls).toBe(2);
		expect(wait).toHaveBeenCalledTimes(1);
	});
});
