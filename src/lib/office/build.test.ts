import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

import { invoke } from '@tauri-apps/api/core';
import { buildOffice, pickFormat, type OfficeRequest } from './build.ts';

const noGif = vi.fn();
const req = (tool: OfficeRequest['tool'], args: Record<string, unknown>): OfficeRequest => ({
	tool,
	args,
	workdir: '/w',
	locale: 'en-US'
});

beforeEach(() => {
	vi.mocked(invoke).mockReset();
	noGif.mockReset();
});

describe('pickFormat', () => {
	it('takes the format from the extension, and refuses others as the window does', () => {
		expect(pickFormat('fs_write_document', ' Report.PDF ')).toEqual({
			path: 'Report.PDF',
			ext: 'pdf'
		});
		expect(pickFormat('fs_write_spreadsheet', 'data.csv')).toEqual({
			error:
				'fs_write_spreadsheet writes .xlsx, .ods files: end the path with one of those. For .csv use fs_write_text.'
		});
		expect(pickFormat('fs_write_slides', '')).toEqual({
			error: 'fs_write_slides needs a path ending in .pptx, .odp.'
		});
	});
});

describe('buildOffice', () => {
	it('builds a PDF with its page count', async () => {
		const out = await buildOffice(
			req('fs_write_document', { path: 'r.pdf', content: '# Hi\n\nText.' }),
			noGif
		);
		if ('error' in out) throw new Error(out.error);
		expect(out.ext).toBe('pdf');
		expect(out.pages).toBe(1);
		expect(atob(out.bytes!).startsWith('%PDF-')).toBe(true);
	});

	it('refuses empty content before building', async () => {
		const out = await buildOffice(
			req('fs_write_document', { path: 'r.docx', content: ' ' }),
			noGif
		);
		expect(out).toEqual({ error: expect.stringContaining('requires non-empty content') });
	});

	it('says a picture it could not read, as the window does', async () => {
		vi.mocked(invoke).mockRejectedValue(new Error('path escapes working directory'));
		const out = await buildOffice(
			req('fs_write_document', { path: 'r.docx', content: '![a](../x.png)' }),
			noGif
		);
		expect(out).toEqual({
			error: expect.stringMatching(
				/^fs_write_document failed: path escapes working directory\. File tools only reach/
			)
		});
	});

	it('hands sheets to Rust tidied and checked', async () => {
		const ok = await buildOffice(
			req('fs_write_spreadsheet', { path: 's.xlsx', sheets: [{ name: 'A', rows: [['n'], [1]] }] }),
			noGif
		);
		expect(ok).toEqual({
			path: 's.xlsx',
			ext: 'xlsx',
			sheets: [{ name: 'A', rows: [['n'], ['1']] }],
			notes: []
		});
		const stub = await buildOffice(
			req('fs_write_spreadsheet', { path: 's.xlsx', sheets: [{ name: 'A', rows: [['n']] }] }),
			noGif
		);
		expect(stub).toEqual({ error: expect.stringContaining('only a header row') });
	});

	it('folds an .odp deck and says what it left out', async () => {
		const out = await buildOffice(
			req('fs_write_slides', {
				path: 'd.odp',
				theme: 'dark',
				orientation: 'portrait',
				slides: [{ title: 'One', bullets: 'a\nb' }]
			}),
			noGif
		);
		if ('error' in out) throw new Error(out.error);
		expect(out.orientation).toBe('portrait');
		expect(out.slides?.[0].bullets).toEqual(['a', 'b']);
		expect(out.notes).toEqual(['.odp is plainer than .pptx: the theme was not used.']);
	});

	it('builds a .pptx', async () => {
		const out = await buildOffice(
			req('fs_write_slides', { path: 'd.pptx', slides: [{ title: 'One', bullets: ['a'] }] }),
			noGif
		);
		if ('error' in out) throw new Error(out.error);
		expect(atob(out.bytes!).startsWith('PK')).toBe(true);
	});
});
