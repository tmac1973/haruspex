/**
 * `check_3d` with no window: the page the app opens in headless Chromium
 * (`GET /check3d?t=<token>` on its loopback server) loads this as
 * `static/helpers/check3d-runner.js` and calls `window.__hxCheck3d`. The host
 * reaches the app over same-origin fetch, each request carrying the page's
 * token in `x-hx-token`:
 *
 * - `POST /host/read` `{ path }` → the file's bytes; any other status throws
 *   the body's text.
 * - `POST /host/write-limit` `{ path }` → `{ refusal }`: why the turn may not
 *   write there, asked before the GLB is written so a refused write still
 *   reports on the model, as in the window.
 * - `POST /host/write?path=…` (the bytes) → `{ refusal }`. The app applies
 *   the turn's write limit here too.
 * - `POST /host/frame` (the HTML) → `{ url }`, where the app serves it for the
 *   sandboxed frame.
 * - `POST /host/progress` `{ stage }`, not awaited.
 *
 * The app attaches the reply's sheet itself, and cancels by closing the tab.
 */
import { runCheck3d, type Check3dHost, type Check3dReply } from '#lib/helpers/three/call.ts';
import { errMessage } from '#lib/utils/error.ts';
import { runFrameAt } from '#lib/sandbox/frameAt.ts';

export interface Check3dRunOptions {
	/** The folder paths resolve against; null leaves them as given. */
	cwd: string | null;
	/** Whether the model that asked can see the sheet. */
	canSee: boolean;
}

/** The page's token, from its `?t=`. */
export function pageToken(search = globalThis.location?.search ?? ''): string {
	return new URLSearchParams(search).get('t') ?? '';
}

/** A host over the app's loopback endpoints, authorised by `token`. */
export function fetchHost(
	token: string,
	opts: Check3dRunOptions,
	fetchFn: typeof fetch = globalThis.fetch.bind(globalThis)
): Check3dHost {
	const post = (url: string, body: BodyInit, type: string) =>
		fetchFn(url, {
			method: 'POST',
			headers: { 'x-hx-token': token, 'content-type': type },
			body
		});
	const postJson = (url: string, value: unknown) =>
		post(url, JSON.stringify(value), 'application/json');
	const ok = async (res: Response) => {
		if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
		return res;
	};

	return {
		read: async (path) => {
			const res = await ok(await postJson('/host/read', { path }));
			return Array.from(new Uint8Array(await res.arrayBuffer()));
		},
		write: async (path, bytes) => {
			const url = `/host/write?path=${encodeURIComponent(path)}`;
			const body = new Uint8Array(bytes);
			const res = await ok(await post(url, body, 'application/octet-stream'));
			const reply = (await res.json()) as { refusal?: string | null };
			return reply.refusal ?? null;
		},
		writeLimit: async (path) => {
			const res = await ok(await postJson('/host/write-limit', { path }));
			return ((await res.json()) as { refusal?: string | null }).refusal ?? null;
		},
		cwd: opts.cwd,
		runFrame: (html, frameOpts) =>
			runFrameAt(
				async (doc) => {
					const res = await ok(await post('/host/frame', doc, 'text/html'));
					return ((await res.json()) as { url: string }).url;
				},
				html,
				frameOpts
			),
		attachSheet: () => opts.canSee,
		onProgress: (stage) => {
			void postJson('/host/progress', { stage }).catch(() => {});
		}
	};
}

/**
 * Run one `check_3d` call over the app's endpoints. A throw comes back as an
 * `{ error }` reply, so the app always gets one.
 */
export async function runCheck3dHeadless(
	args: Record<string, unknown>,
	opts: Check3dRunOptions,
	token = pageToken(),
	fetchFn?: typeof fetch
): Promise<Check3dReply> {
	try {
		return await runCheck3d(args, fetchHost(token, opts, fetchFn));
	} catch (e) {
		return { error: errMessage(e) };
	}
}
