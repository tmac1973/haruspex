/**
 * The desktop window's own prompts, answered in a browser on Remote control.
 *
 * With the window open, it runs some of a browser turn's tools itself (a
 * generated picture's save, a sandbox run, an MCP tool…), and their questions
 * ("File already exists", "Run this code?") open in the window's dialogs. The
 * window lists them as engine prompts (`engine/prompts.svelte.ts`): this
 * follows them over `/api/v1/op/events` and `/api/v1/op`, and opens the same
 * dialog here through the peers' prompt bridge. Whichever screen answers
 * first wins; the other's dialog goes away.
 *
 * Questions core asks itself (`promptRequest`) come through the core event
 * stream instead (`stores/coreEventBridge.svelte.ts`): the window never lists them.
 */
import { hookPromptSource, type PromptClient } from '#lib/peers/promptBridge.svelte.ts';
import { PromptListReads } from '#lib/engine/promptList.ts';
import type { EngineOp, Prompt } from '#lib/engine/types.ts';
import { errMessage } from '#lib/utils/error.ts';

const HEADERS = { 'Content-Type': 'application/json', 'X-Haruspex': '1' };
/** Wait before following the stream again after it drops, growing to the cap. */
const RETRY_MS = 2_000;
const RETRY_MAX_MS = 30_000;

/** A refusal the stream won't get past by trying again: no window behind this server, or no access. */
export class StopFollowing extends Error {}

export async function windowOp<T>(operation: EngineOp, fetcher: typeof fetch = fetch): Promise<T> {
	const res = await fetcher('/api/v1/op', {
		method: 'POST',
		credentials: 'same-origin',
		headers: HEADERS,
		body: JSON.stringify(operation)
	});
	const body = (await res.json().catch(() => null)) as { value?: T; error?: string } | null;
	if (!res.ok) throw new Error(body?.error || `${operation.type} failed (${res.status})`);
	return body?.value as T;
}

type Listener<A> = (a: A) => void;

/** The window's prompts, as the bridge reads them. */
export class WindowPrompts implements PromptClient {
	prompts: Record<string, Prompt> = {};
	private added = new Set<Listener<Prompt>>();
	private removed = new Set<Listener<string>>();
	private reads = new PromptListReads();

	constructor(private fetcher: typeof fetch = fetch) {}

	onPrompt(cb: Listener<Prompt>): () => void {
		this.added.add(cb);
		return () => this.added.delete(cb);
	}

	onPromptGone(cb: Listener<string>): () => void {
		this.removed.add(cb);
		return () => this.removed.delete(cb);
	}

	op(operation: EngineOp): Promise<unknown> {
		return windowOp(operation, this.fetcher);
	}

	/** One event from the window's stream. */
	event(e: Record<string, unknown>): void {
		if (e.type === 'prompt') {
			const p = e.prompt as Prompt;
			this.reads.noteEvent(p.promptId);
			this.prompts[p.promptId] = p;
			for (const cb of this.added) cb(p);
		} else if (e.type === 'prompt-cleared') {
			this.reads.noteEvent(String(e.promptId));
			this.cleared(String(e.promptId));
		} else if (e.type === 'ready' || e.type === 'resync-all') {
			void this.refresh();
		}
	}

	/** Read the whole list again: say what came and went meanwhile. */
	async refresh(): Promise<void> {
		let open: Record<string, Prompt> | undefined;
		try {
			open = await this.reads.read(
				async () => (await windowOp<Prompt[]>({ type: 'prompts.list' }, this.fetcher)) ?? [],
				() => this.prompts
			);
		} catch (e) {
			console.warn('Window prompts: listing', errMessage(e));
			return;
		}
		if (!open) return;
		const before = this.prompts;
		this.prompts = open;
		for (const id of Object.keys(before)) if (!(id in open)) this.cleared(id, false);
		for (const p of Object.values(open))
			if (!(p.promptId in before)) for (const cb of this.added) cb(p);
	}

	private cleared(id: string, drop = true): void {
		if (drop) delete this.prompts[id];
		for (const cb of this.removed) cb(id);
	}
}

/** Each `data:` line of a server-sent event stream, parsed, until the stream ends. */
export async function readEvents(
	res: Response,
	onEvent: (e: Record<string, unknown>) => void
): Promise<void> {
	if (!res.body) return;
	const reader = res.body.getReader();
	const decoder = new TextDecoder();
	let buffer = '';
	for (;;) {
		const { value, done } = await reader.read();
		if (done) return;
		buffer += decoder.decode(value, { stream: true });
		let cut: number;
		while ((cut = buffer.indexOf('\n\n')) >= 0) {
			const frame = buffer.slice(0, cut);
			buffer = buffer.slice(cut + 2);
			const data = frame
				.split('\n')
				.filter((line) => line.startsWith('data:'))
				.map((line) => line.slice(5).trimStart())
				.join('\n');
			if (!data) continue;
			try {
				onEvent(JSON.parse(data) as Record<string, unknown>);
			} catch {
				// Not JSON: skip the frame.
			}
		}
	}
}

/** Follow the window's events until `signal` aborts, or the server says there's nothing to follow. */
export async function followWindowEvents(
	client: WindowPrompts,
	signal: AbortSignal,
	fetcher: typeof fetch = fetch,
	wait: (ms: number) => Promise<void> = (ms) => new Promise((r) => setTimeout(r, ms))
): Promise<void> {
	let delay = RETRY_MS;
	while (!signal.aborted) {
		try {
			const res = await fetcher('/api/v1/op/events', {
				credentials: 'same-origin',
				headers: { 'X-Haruspex': '1' },
				signal
			});
			// No window here (a server with none, or one from before this
			// route), or this page may not read it: nothing will change that.
			if (res.status === 404 || res.status === 401 || res.status === 403) {
				throw new StopFollowing(`window events: ${res.status}`);
			}
			if (!res.ok) throw new Error(`window events: ${res.status}`);
			delay = RETRY_MS;
			await readEvents(res, (e) => client.event(e));
		} catch (e) {
			if (signal.aborted || e instanceof StopFollowing) return;
			console.warn('Window prompts: events', errMessage(e));
		}
		if (signal.aborted) return;
		await wait(delay);
		delay = Math.min(delay * 2, RETRY_MAX_MS);
	}
}

let stopRunning: (() => void) | null = null;

/** In a browser: open the window's prompts here too, from now on. */
export function startWindowPrompts(): () => void {
	if (stopRunning) return stopRunning;
	const client = new WindowPrompts();
	const abort = new AbortController();
	const unhook = hookPromptSource(
		{ id: 'window', name: 'the desktop app', client },
		// The window notifies; a browser tab has nothing to add.
		{ notify: () => {}, focused: () => true }
	);
	void followWindowEvents(client, abort.signal);
	stopRunning = () => {
		abort.abort();
		unhook();
		stopRunning = null;
	};
	return stopRunning;
}
