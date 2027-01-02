import { afterEach, expect, it, vi } from 'vitest';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { stagePart } from '#lib/email/parts.ts';

afterEach(() => {
	__setTransportRuntimeForTest(null);
	vi.unstubAllGlobals();
});

it("uploads a browser's file, then stages it for the message", async () => {
	__setTransportRuntimeForTest('browser');
	const fetchMock = vi.fn(async (url: string, init: RequestInit) => {
		const answer = url.startsWith('/api/v1/upload/') ? { id: 'up-1.pdf' } : 'part-1';
		return new Response(JSON.stringify(answer), { status: init ? 200 : 500 });
	});
	vi.stubGlobal('fetch', fetchMock);
	await expect(stagePart('a.pdf', 'application/pdf', new Uint8Array([1]))).resolves.toBe('part-1');
	const [url, init] = fetchMock.mock.calls[1];
	expect(url).toBe('/api/v1/rpc/email_part_stage_upload');
	expect(JSON.parse(init.body as string)).toEqual({
		upload: 'up-1.pdf',
		name: 'a.pdf',
		mime: 'application/pdf'
	});
});
