import { afterEach, describe, expect, it, vi } from 'vitest';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { downloadBytes, downloadUrl, hasSaveDialog } from '#lib/utils/download.ts';

afterEach(() => {
	__setTransportRuntimeForTest(null);
	vi.restoreAllMocks();
});

/** The anchors a download clicked, with the name each saved as. */
function spyClicks(): { href: string; download: string }[] {
	const clicks: { href: string; download: string }[] = [];
	vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (
		this: HTMLAnchorElement
	) {
		clicks.push({ href: this.href, download: this.download });
	});
	return clicks;
}

describe('download', () => {
	it('has a save dialog only in the desktop window', () => {
		__setTransportRuntimeForTest('tauri');
		expect(hasSaveDialog()).toBe(true);
		__setTransportRuntimeForTest('browser');
		expect(hasSaveDialog()).toBe(false);
	});

	it('downloads a URL under the given name', () => {
		const clicks = spyClicks();
		downloadUrl('/api/v1/media/notebook-files/abc', 'report.pdf');
		expect(clicks).toEqual([
			{ href: 'http://localhost:3000/api/v1/media/notebook-files/abc', download: 'report.pdf' }
		]);
	});

	it('downloads bytes and text through a blob URL', async () => {
		const clicks = spyClicks();
		const blobs: Blob[] = [];
		vi.spyOn(URL, 'createObjectURL').mockImplementation((b) => {
			blobs.push(b as Blob);
			return 'blob:x';
		});
		downloadBytes('a,b\n', 'table.csv', 'text/csv');
		expect(clicks).toEqual([{ href: 'blob:x', download: 'table.csv' }]);
		expect(blobs[0].type).toBe('text/csv');
		expect(await blobs[0].text()).toBe('a,b\n');
	});
});
