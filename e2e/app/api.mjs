/**
 * The unified server on 8788, as another computer, a browser or a script
 * sees it: over HTTPS, pinned to the app's own certificate. For the specs
 * in `specs/api-*.e2e.mjs`, which turn Remote control on in the test build
 * (through its drive hooks) and then talk to it only over HTTP.
 */
import { createServer } from 'node:net';
import { pinnedFetch } from '../../scripts/drive/https.mjs';

/** Call a drive hook in the page (`src/lib/e2e/driveHooks.ts`). */
export async function hook(name, ...args) {
	const res = await browser.execute(
		async (name, args) => {
			const hooks = window.__haruspexDrive;
			if (!hooks) return { error: 'no drive hooks: rebuild with npm run e2e:app:build' };
			try {
				return { value: await hooks[name](...args) };
			} catch (e) {
				return { error: String(e?.message ?? e) };
			}
		},
		name,
		args
	);
	if (res.error) throw new Error(`${name}: ${res.error}`);
	return res.value;
}

/** A port nothing listens on now. */
export function freePort() {
	return new Promise((resolve, reject) => {
		const srv = createServer();
		srv.unref();
		srv.on('error', reject);
		srv.listen(0, '127.0.0.1', () => {
			const { port } = srv.address();
			srv.close(() => resolve(port));
		});
	});
}

/**
 * Turn Remote control on (this computer only) with a device that has every
 * permission, and return a client for it.
 */
export async function startApi() {
	const port = await freePort();
	const { base, token, certificate } = await hook('ownerApi', port);
	return new Api(base, token, pinnedFetch(certificate));
}

export class Api {
	constructor(base, token, fetch) {
		this.base = base;
		this.token = token;
		this.fetch = fetch;
	}

	/**
	 * One request. `as`: 'owner' (the device's token, the default), 'none',
	 * or a cookie header value. A cookie request carries `X-Haruspex: 1`
	 * unless `csrf: false`.
	 */
	async request(method, path, { body, as = 'owner', csrf = true, headers = {}, raw } = {}) {
		const h = { ...headers };
		if (as === 'owner') h.Authorization = `Bearer ${this.token}`;
		else if (as !== 'none') {
			h.Cookie = as;
			if (csrf) h['X-Haruspex'] = '1';
		}
		let payload;
		if (raw !== undefined) payload = raw;
		else if (body !== undefined) {
			h['Content-Type'] = 'application/json';
			payload = JSON.stringify(body);
		}
		const res = await this.fetch(`${this.base}${path}`, { method, headers: h, body: payload });
		const text = await res.text();
		let json = null;
		try {
			json = text ? JSON.parse(text) : null;
		} catch {
			// Not JSON: HTML or bytes.
		}
		return { status: res.status, headers: res.headers, text, json };
	}

	get(path, opts) {
		return this.request('GET', path, opts);
	}

	post(path, body, opts = {}) {
		return this.request('POST', path, { ...opts, body });
	}

	/** `POST /api/v1/rpc/{cmd}`. */
	rpc(cmd, args = {}, opts = {}) {
		return this.post(`/api/v1/rpc/${cmd}`, args, opts);
	}

	/** Like {@link rpc}, failing the test on anything but 200. */
	async ok(cmd, args = {}, opts = {}) {
		const r = await this.rpc(cmd, args, opts);
		if (r.status !== 200) throw new Error(`${cmd}: HTTP ${r.status}: ${r.text.slice(0, 300)}`);
		return r.json;
	}

	/**
	 * Read `/api/v1/events` until `until(events)` holds or `ms` pass, and
	 * return the events (`{ seq, event }`) seen.
	 */
	async events(until, { ms = 30_000, as = 'owner' } = {}) {
		const controller = new AbortController();
		const timer = setTimeout(() => controller.abort(), ms);
		const headers = { Accept: 'text/event-stream' };
		if (as === 'owner') headers.Authorization = `Bearer ${this.token}`;
		else if (as !== 'none') headers.Cookie = as;
		const seen = [];
		try {
			const res = await this.fetch(`${this.base}/api/v1/events`, {
				headers,
				signal: controller.signal
			});
			if (res.status !== 200) throw new Error(`events: HTTP ${res.status}`);
			let buffer = '';
			for await (const chunk of res.body) {
				buffer += chunk;
				let end;
				while ((end = buffer.indexOf('\n\n')) >= 0) {
					const frame = buffer.slice(0, end);
					buffer = buffer.slice(end + 2);
					const data = frame
						.split('\n')
						.filter((l) => l.startsWith('data:'))
						.map((l) => l.slice(5).trim())
						.join('\n');
					if (!data) continue;
					try {
						seen.push(JSON.parse(data));
					} catch {
						// A keep-alive or a frame that isn't JSON.
					}
					if (until(seen)) {
						controller.abort();
						return seen;
					}
				}
			}
		} catch (e) {
			if (e?.name !== 'AbortError' && !controller.signal.aborted) throw e;
		} finally {
			clearTimeout(timer);
		}
		return seen;
	}
}

/** The `name=value` a response's `Set-Cookie` gives for `name`, if any. */
export function cookieFrom(res, name) {
	const set = res.headers.get('set-cookie') ?? '';
	const match = set.match(new RegExp(`(?:^|, )(${name}=[^;]*)`));
	return match ? match[1] : null;
}

/** That cookie's whole `Set-Cookie` line. */
export function setCookieLine(res, name) {
	const set = res.headers.get('set-cookie') ?? '';
	return set.split(/, (?=[a-z_]+=)/).find((line) => line.startsWith(`${name}=`)) ?? null;
}

/** Wait until `check()` returns something truthy, and return it. */
export async function eventually(check, { ms = 30_000, every = 300, what = 'it' } = {}) {
	const end = Date.now() + ms;
	for (;;) {
		const v = await check();
		if (v) return v;
		if (Date.now() > end) throw new Error(`${what} never happened`);
		await new Promise((r) => setTimeout(r, every));
	}
}
