import { describe, expect, it } from 'vitest';
import { EngineClient } from './client.svelte.ts';
import type { StreamEvent, Transport } from './transport.ts';
import type { Prompt } from './types.ts';
import { WindowPrompts } from '#lib/stores/windowPrompts.ts';

const prompt = (promptId: string) => ({ promptId, sessionId: 's1' }) as Prompt;
const flush = () => new Promise((r) => setTimeout(r));

/** A client of each kind, whose prompt list the test answers when it likes. */
const clients = {
	EngineClient: () => {
		let answer: (list: Prompt[]) => void = () => {};
		let push: (e: StreamEvent) => void = () => {};
		const client = new EngineClient({
			op: ((o: { type: string }) =>
				o.type === 'prompts.list'
					? new Promise<Prompt[]>((r) => (answer = r))
					: Promise.resolve([])) as Transport['op'],
			events: (on) => ((push = on), () => {}),
			upload: async () => ({ hash: '' })
		});
		client.start();
		return {
			client,
			push: (e: object) => push(e as StreamEvent),
			answer: (list: Prompt[]) => answer(list)
		};
	},
	WindowPrompts: () => {
		let answer: (res: Response) => void = () => {};
		const client = new WindowPrompts(
			(() => new Promise<Response>((r) => (answer = r))) as typeof fetch
		);
		return {
			client,
			push: (e: object) => client.event(e as Record<string, unknown>),
			answer: (list: Prompt[]) => answer(new Response(JSON.stringify({ value: list })))
		};
	}
};

describe.each(Object.entries(clients))('%s, reading the list on a reconnect', (_name, make) => {
	it('keeps a prompt asked after the list was made', async () => {
		const { client, push, answer } = make();
		const gone: string[] = [];
		client.onPromptGone((id) => gone.push(id));
		push({ type: 'ready' });
		await flush();
		push({ type: 'prompt', seq: 1, sessionId: 's1', prompt: prompt('new') });
		answer([prompt('listed')]);
		await flush();
		expect(gone).toEqual([]);
		expect(Object.keys(client.prompts).sort()).toEqual(['listed', 'new']);
	});

	it('does not bring back a prompt answered after the list was made', async () => {
		const { client, push, answer } = make();
		const arrived: string[] = [];
		client.onPrompt((p) => arrived.push(p.promptId));
		push({ type: 'ready' });
		await flush();
		push({ type: 'prompt-cleared', seq: 1, sessionId: 's1', promptId: 'done' });
		answer([prompt('done')]);
		await flush();
		expect(arrived).toEqual([]);
		expect(client.prompts).toEqual({});
	});

	it('drops a prompt that went while disconnected', async () => {
		const { client, push, answer } = make();
		push({ type: 'prompt', seq: 1, sessionId: 's1', prompt: prompt('old') });
		const gone: string[] = [];
		client.onPromptGone((id) => gone.push(id));
		push({ type: 'ready' });
		await flush();
		answer([]);
		await flush();
		expect(gone).toEqual(['old']);
		expect(client.prompts).toEqual({});
	});
});
