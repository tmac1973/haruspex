import { describe, it, expect } from 'vitest';

import {
	documentBlock,
	MAX_DOC_CHARS,
	readerFor,
	splitDocuments,
	splitPath,
	withoutDocumentText
} from './droppedFiles';

describe('dropped documents', () => {
	it('picks a reader by extension', () => {
		expect(readerFor('Report.PDF')).toBe('pdf');
		expect(readerFor('a.docx')).toBe('docx');
		expect(readerFor('prices.xlsx')).toBe('xlsx');
		expect(readerFor('notes.md')).toBe('text');
		expect(readerFor('photo.png')).toBeNull();
	});

	it('splits Unix and Windows paths', () => {
		expect(splitPath('/home/u/doc.pdf')).toEqual({ dir: '/home/u', name: 'doc.pdf' });
		expect(splitPath('C:\\Users\\u\\doc.pdf')).toEqual({ dir: 'C:\\Users\\u', name: 'doc.pdf' });
		expect(splitPath('/doc.pdf')).toEqual({ dir: '/', name: 'doc.pdf' });
	});

	it('names the file and hash, and cuts long text', () => {
		const file = { hash: 'a'.repeat(64), name: 'prices.pdf', mime: 'application/pdf', size: 1 };
		const block = documentBlock(file, 'x'.repeat(MAX_DOC_CHARS + 10));
		expect(block).toContain(`prices.pdf (file: ${'a'.repeat(64)})`);
		expect(block).toContain('(cut off here)');
	});

	it('shows a message without its documents’ text, and takes it apart again', () => {
		const block = (name: string, text: string) =>
			documentBlock({ hash: 'b'.repeat(64), name, mime: 'text/plain', size: 1 }, text);
		const a = block('prices.pdf', 'Bolt 0.10');
		const b = block('notes.md', '# Notes');
		const message = `Compare these\n\n${a}\n\n${b}`;
		expect(withoutDocumentText(message)).toBe('Compare these\n\n📎 prices.pdf\n\n📎 notes.md');
		expect(splitDocuments(message)).toEqual({
			text: 'Compare these',
			docs: [
				{ name: 'prices.pdf', block: a },
				{ name: 'notes.md', block: b }
			]
		});
		expect(splitDocuments('Just words')).toEqual({ text: 'Just words', docs: [] });
	});
});
