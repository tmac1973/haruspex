import { afterEach, describe, expect, it, vi } from 'vitest';
import { fetchHost, pageToken, runCheck3dHeadless } from '#lib/sandbox/check3dRunner.ts';

type Handler = (url: string, init: RequestInit) => Response | Promise<Response>;

function mockFetch(handler: Handler) {
	return vi.fn<typeof fetch>(async (input, init) => handler(String(input), init ?? {}));
}

const json = (value: unknown) =>
	new Response(JSON.stringify(value), { headers: { 'content-type': 'application/json' } });

function header(init: RequestInit, name: string): string | undefined {
	return (init.headers as Record<string, string>)[name];
}

const opts = { cwd: '/work', canSee: true };

afterEach(() => {
	document.querySelectorAll('iframe').forEach((f) => f.remove());
});

describe('pageToken', () => {
	it('reads t from the query', () => {
		expect(pageToken('?t=abc%2B1')).toBe('abc+1');
		expect(pageToken('')).toBe('');
	});
});

describe('fetchHost', () => {
	it('reads bytes with the token and the path', async () => {
		const fetchFn = mockFetch(() => new Response(new Uint8Array([1, 2, 255])));
		const host = fetchHost('tok', opts, fetchFn);
		expect(await host.read('/work/a.glb')).toEqual([1, 2, 255]);
		const [url, init] = fetchFn.mock.calls[0];
		expect(url).toBe('/host/read');
		expect(init?.method).toBe('POST');
		expect(header(init!, 'x-hx-token')).toBe('tok');
		expect(JSON.parse(String(init?.body))).toEqual({ path: '/work/a.glb' });
	});

	it("throws a failed read's text", async () => {
		const host = fetchHost(
			'tok',
			opts,
			mockFetch(() => new Response('No such file: a.js', { status: 404 }))
		);
		await expect(host.read('/work/a.js')).rejects.toThrow('No such file: a.js');
	});

	it('writes bytes and returns the refusal', async () => {
		const fetchFn = mockFetch(() => json({ refusal: 'Outside the session folder.' }));
		const host = fetchHost('tok', opts, fetchFn);
		const refusal = await host.write('/work/out dir/a&b.glb', new Uint8Array([9, 8]));
		expect(refusal).toBe('Outside the session folder.');
		const [url, init] = fetchFn.mock.calls[0];
		expect(url).toBe('/host/write?path=%2Fwork%2Fout%20dir%2Fa%26b.glb');
		expect(header(init!, 'x-hx-token')).toBe('tok');
		expect(Array.from(init?.body as Uint8Array)).toEqual([9, 8]);
	});

	it('returns null when the write went through', async () => {
		const host = fetchHost(
			'tok',
			opts,
			mockFetch(() => json({ refusal: null }))
		);
		expect(await host.write('/work/a.glb', new Uint8Array())).toBeNull();
	});

	it('posts progress without waiting, and ignores its failure', async () => {
		const fetchFn = mockFetch(() => Promise.reject(new Error('gone')));
		fetchHost('tok', opts, fetchFn).onProgress?.('Building');
		await new Promise((r) => setTimeout(r, 0));
		const [url, init] = fetchFn.mock.calls[0];
		expect(url).toBe('/host/progress');
		expect(header(init!, 'x-hx-token')).toBe('tok');
		expect(JSON.parse(String(init?.body))).toEqual({ stage: 'Building' });
	});

	it("asks the app's write limit before writing", async () => {
		const fetchFn = mockFetch(() => json({ refusal: 'Read-only session.' }));
		const host = fetchHost('tok', opts, fetchFn);
		expect(await host.writeLimit?.('/work/a.glb')).toBe('Read-only session.');
		const [url, init] = fetchFn.mock.calls[0];
		expect(url).toBe('/host/write-limit');
		expect(header(init!, 'x-hx-token')).toBe('tok');
		expect(JSON.parse(String(init?.body))).toEqual({ path: '/work/a.glb' });
		const free = fetchHost(
			'tok',
			opts,
			mockFetch(() => json({ refusal: null }))
		);
		expect(await free.writeLimit?.('/work/a.glb')).toBeNull();
	});

	it('has the given cwd, and attaches as canSee says', () => {
		const host = fetchHost(
			'tok',
			opts,
			mockFetch(() => json({}))
		);
		expect(host.cwd).toBe('/work');
		expect(host.attachSheet('a.js', 'data:')).toBe(true);
		expect(fetchHost('t', { cwd: null, canSee: false }).attachSheet('a', 'b')).toBe(false);
	});

	it('registers the frame over /host/frame and loads its URL', async () => {
		const fetchFn = mockFetch(() => json({ url: 'http://127.0.0.1:5555/host/frame/7?t=tok' }));
		const host = fetchHost('tok', opts, fetchFn);
		const run = host.runFrame('<p>x</p>', {
			timeoutMs: 10_000,
			onTimeout: (ctl) => ctl.done(),
			onMessage: (_d, ctl) => ctl.done()
		});
		await vi.waitFor(() => expect(document.querySelector('iframe')).not.toBeNull());
		const [url, init] = fetchFn.mock.calls[0];
		expect(url).toBe('/host/frame');
		expect(init?.body).toBe('<p>x</p>');
		expect(header(init!, 'content-type')).toBe('text/html');
		const iframe = document.querySelector('iframe')!;
		expect(iframe.getAttribute('src')).toBe('http://127.0.0.1:5555/host/frame/7?t=tok');
		window.dispatchEvent(new MessageEvent('message', { data: {}, source: iframe.contentWindow }));
		await run;
	});
});

describe('runCheck3dHeadless', () => {
	it("returns the parser's error for bad arguments", async () => {
		const fetchFn = mockFetch(() => json({}));
		const reply = await runCheck3dHeadless({}, opts, 'tok', fetchFn);
		expect(reply).toHaveProperty('error');
		expect(fetchFn).not.toHaveBeenCalled();
	});

	it('turns a failed read into a reply', async () => {
		const fetchFn = mockFetch(() => new Response('Permission denied', { status: 403 }));
		const reply = await runCheck3dHeadless({ path: 'a.glb' }, opts, 'tok', fetchFn);
		expect(JSON.stringify(reply)).toContain('Permission denied');
	});
});
