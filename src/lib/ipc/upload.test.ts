import { afterEach, describe, expect, it, vi } from 'vitest';
import { pickBrowserFiles, uploadFile } from '#lib/ipc/upload.ts';

afterEach(() => vi.unstubAllGlobals());

describe('uploadFile', () => {
	it('posts the bytes with the name and type, and returns the answer', async () => {
		const fetchMock = vi.fn(
			async () => new Response(JSON.stringify({ hash: 'h', name: 'a b.png' }), { status: 200 })
		);
		vi.stubGlobal('fetch', fetchMock);
		const file = new File([new Uint8Array([1, 2, 3])], 'a b.png', { type: 'image/png' });
		await expect(uploadFile('notebook-file', file)).resolves.toEqual({
			hash: 'h',
			name: 'a b.png'
		});
		const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
		expect(url).toBe('/api/v1/upload/notebook-file');
		expect(init.method).toBe('POST');
		expect(init.body).toBe(file);
		expect(init.headers).toMatchObject({
			'X-Haruspex': '1',
			'X-Name': 'a%20b.png',
			'X-Mime': 'image%2Fpng'
		});
	});

	it("throws the server's reason when it refuses", async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(
				async () =>
					new Response(JSON.stringify({ error: 'Files over 200 MB can’t be added.' }), {
						status: 400
					})
			)
		);
		await expect(uploadFile('notebook-file', new File(['x'], 'big.bin'))).rejects.toThrow(
			'Files over 200 MB can’t be added.'
		);
	});
});

describe('pickBrowserFiles', () => {
	it('opens a file input and gives back what was picked', async () => {
		const click = vi.spyOn(HTMLInputElement.prototype, 'click').mockImplementation(() => {});
		const picked = pickBrowserFiles({ multiple: true, accept: 'image/*' });
		const input = document.querySelector('input[type=file]') as HTMLInputElement;
		expect(click).toHaveBeenCalled();
		expect(input.multiple).toBe(true);
		expect(input.accept).toBe('image/*');
		const f = new File(['x'], 'cat.png');
		Object.defineProperty(input, 'files', { value: [f] });
		input.dispatchEvent(new Event('change'));
		await expect(picked).resolves.toEqual([f]);
		expect(document.querySelector('input[type=file]')).toBeNull();
		click.mockRestore();
	});

	it('gives an empty list when cancelled', async () => {
		const click = vi.spyOn(HTMLInputElement.prototype, 'click').mockImplementation(() => {});
		const picked = pickBrowserFiles();
		(document.querySelector('input[type=file]') as HTMLInputElement).dispatchEvent(
			new Event('cancel')
		);
		await expect(picked).resolves.toEqual([]);
		click.mockRestore();
	});
});
