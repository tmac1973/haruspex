/**
 * When a background task ends, the Chat conversation or Code session that
 * started it gets a follow-up turn saying how it went.
 *
 * The notice waits in the registry (Rust) until its owner takes it, so it
 * survives a reload and a restart. Each owner registers a handler; when one
 * of its tasks ends the handler is told, and the owner calls `takeNotices`
 * once it is idle. Chat conversations live only in the main window, so only
 * the Chat store there registers the `chat:*` handler. A Code session that
 * isn't loaded has no handler: its notices wait until it is opened.
 *
 * In a browser nothing is taken: the computer it talks to gives the notice
 * turn itself (`host_tools::task_notices` on the server; the window on the
 * desktop), and the turn reaches every open page as any other turn does. A
 * browser taking it raced every other device for it, and the device that
 * won might close before its turn ran.
 *
 * Deliberately free of store imports, like `#lib/shell/backgroundWatch.ts`,
 * so the stores can import it.
 */
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { imageDataUrl, readCachedImage } from '#lib/image/bytes.ts';
import { joinNotices } from '#lib/tasks/noticeText.ts';

/** The most pictures one notice turn shows the model. */
const MAX_NOTICE_IMAGES = 6;
import type { BackgroundTask } from '#lib/tasks/types.ts';

/** Told an owner's task ended; the task comes too, for what to call it. */
type Handler = (owner: string, task?: BackgroundTask) => void;

const handlers = new Map<string, Handler>();

/** The owner string a tool records for its turn: its Code session, or its chat. */
export function taskOwner(ctx: { conversationId?: string; codeSessionId?: string }): string {
	if (ctx.codeSessionId) return `code:${ctx.codeSessionId}`;
	if (ctx.conversationId) return `chat:${ctx.conversationId}`;
	return '';
}

/** A handler for an owner's notices; returns its unregister. */
export function setTaskHandler(owner: string, fn: Handler): () => void {
	handlers.set(owner, fn);
	return () => {
		if (handlers.get(owner) === fn) handlers.delete(owner);
	};
}

/** Every chat owner (`chat:…`) is handled by the one Chat store. */
export function setChatTaskHandler(fn: Handler): () => void {
	return setTaskHandler('chat:*', fn);
}

/** A task ended: tell its owner, if it is here to hear. */
export function noteEnded(t: BackgroundTask): void {
	if (!t.owner || t.noticeDelivered) return;
	const handler =
		handlers.get(t.owner) ?? (t.owner.startsWith('chat:') ? handlers.get('chat:*') : undefined);
	handler?.(t.owner, t);
}

/**
 * Take the owner's waiting notices, as one turn's message. Empty text when
 * there are none (another window, or an earlier take, had them), and always
 * in a browser (see above).
 */
export async function takeNotices(owner: string): Promise<{ text: string; images: string[] }> {
	if (!isTauriRuntime()) return { text: '', images: [] };
	const tasks = await rpc.task_take_notices({ owner }).catch(() => null);
	const notice = joinNotices(Array.isArray(tasks) ? tasks : []);
	return { text: notice.text, images: await asDataUrls(notice.images) };
}

/** Pictures in the image cache, as data URLs a model reads; one that is gone is left out. */
async function asDataUrls(hashes: string[]): Promise<string[]> {
	const out: string[] = [];
	for (const hash of hashes.slice(0, MAX_NOTICE_IMAGES)) {
		try {
			out.push(imageDataUrl(await readCachedImage(hash)));
		} catch {
			// Swept from the cache; the notice still says where it was.
		}
	}
	return out;
}

export function _resetForTests(): void {
	handlers.clear();
}
