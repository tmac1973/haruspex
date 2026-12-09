/**
 * The office builder's line to Rust when it runs in the bundled Node
 * (`nodeEntry.ts`): JSON lines, one per message. Rust sends the request, then
 * a reply for each call; the builder sends its calls, then what it built.
 *
 * Stands in for `@tauri-apps/api/core` in the Node bundle
 * (`scripts/build-office-builder.mjs`), so the builders' own
 * `invoke('fs_read_bytes', …)` reaches Rust, which checks the path against
 * the working folder as the window's command does.
 */
import { createInterface } from 'node:readline';

type Reply = { id: number; ok: boolean; value?: string; error?: string };

/** The commands Rust answers for the builder: a picture's bytes, a GIF as a PNG. */
const CALLS = new Set(['fs_read_bytes', 'gif_to_png']);

let nextId = 1;
const waiting = new Map<number, (r: Reply) => void>();
let request: ((line: unknown) => void) | null = null;

/** Send one message to Rust; resolves once it has gone (a pipe on Windows is async). */
export function send(message: unknown): Promise<void> {
	return new Promise((resolve) =>
		process.stdout.write(`${JSON.stringify(message)}\n`, () => resolve())
	);
}

/** Start reading what Rust sends; resolves to its request. */
export function readRequest(): Promise<unknown> {
	const lines = createInterface({ input: process.stdin });
	lines.on('line', (line) => {
		if (!line.trim()) return;
		const msg = JSON.parse(line) as { request?: unknown; reply?: Reply };
		if (msg.reply) {
			waiting.get(msg.reply.id)?.(msg.reply);
			waiting.delete(msg.reply.id);
		} else if (msg.request !== undefined && request) {
			request(msg.request);
			request = null;
		}
	});
	return new Promise((resolve) => (request = resolve));
}

/** Ask Rust for `cmd`'s bytes (base64 both ways). */
export function call(cmd: string, args: Record<string, unknown>): Promise<Uint8Array> {
	if (!CALLS.has(cmd)) {
		return Promise.reject(new Error(`${cmd} isn't available without the window.`));
	}
	const id = nextId++;
	return new Promise((resolve, reject) => {
		waiting.set(id, (r) =>
			r.ok
				? resolve(new Uint8Array(Buffer.from(r.value ?? '', 'base64')))
				: reject(new Error(r.error ?? `${cmd} failed`))
		);
		void send({ call: { id, cmd, args } });
	});
}

/** `invoke` for the builders in Node: only the calls Rust answers. */
function nodeInvoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
	return call(cmd, args ?? {}) as Promise<T>;
}

export { nodeInvoke as invoke };
