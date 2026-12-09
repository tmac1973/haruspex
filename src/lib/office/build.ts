/**
 * The office writers' files, built with no window: what core asks the
 * bundled Node to make (`#lib/office/nodeEntry.ts`). The same checks and the
 * same builders as the window's tools (`#lib/agent/tools/fs-write.ts`), so a
 * file made here is the file the window makes. Rust then writes it.
 *
 * Pictures are read through `invoke('fs_read_bytes')`, which the Node bundle
 * sends to Rust, so a path is checked against the working folder there.
 */
import { landscapeNote, pdfFromMarkdown, type ImageConverter } from '#lib/documents/pdf.ts';
import { missingNote } from '#lib/documents/glyphs.ts';
import { documentOptions } from '#lib/documents/looks.ts';
import { officeFromMarkdown } from '#lib/documents/officeFile.ts';
import {
	normalizeSheets,
	prepareSlides,
	validateSheets,
	validateTextContent
} from '#lib/office/prepare.ts';
import { loadSlideImages } from '#lib/slides/images.ts';
import { foldForOdp } from '#lib/slides/odp.ts';
import { normalizeOrientation, normalizeTheme } from '#lib/slides/prepare.ts';
import { buildPptx } from '#lib/slides/pptx.ts';
import type { Slide, SlideOrientation } from '#lib/slides/types.ts';
import { invokeFailure } from '#lib/agent/tools/_invokeError.ts';

export type OfficeTool = 'fs_write_document' | 'fs_write_spreadsheet' | 'fs_write_slides';

export interface OfficeRequest {
	tool: OfficeTool;
	args: Record<string, unknown>;
	workdir: string;
	/** The user's language, for the default paper ("en-US" is Letter). */
	locale?: string;
}

/** What Rust writes: the built file, or the data its own writer builds from. */
export type OfficeBuilt =
	| { error: string }
	| {
			path: string;
			ext: string;
			/** The file itself (PDF, Word, ODT, PowerPoint), base64. */
			bytes?: string;
			/** A PDF's page count. */
			pages?: number;
			/** For .xlsx and .ods. */
			sheets?: unknown;
			/** For .odp, with its orientation. */
			slides?: Slide[];
			orientation?: SlideOrientation;
			/** Lines added to "Wrote: …", as the window adds them. */
			notes: string[];
	  };

const FORMATS: Record<OfficeTool, { exts: string[]; hint: string }> = {
	fs_write_document: { exts: ['docx', 'odt', 'pdf'], hint: ' For .md or .txt use fs_write_text.' },
	fs_write_spreadsheet: { exts: ['xlsx', 'ods'], hint: ' For .csv use fs_write_text.' },
	fs_write_slides: { exts: ['pptx', 'odp'], hint: '' }
};

/** The path and its format, or the window's refusal (`byExtension`). */
export function pickFormat(
	tool: OfficeTool,
	raw: unknown
): { path: string; ext: string } | { error: string } {
	const { exts, hint } = FORMATS[tool];
	const list = exts.map((e) => `.${e}`).join(', ');
	const path = typeof raw === 'string' ? raw.trim() : '';
	if (!path) return { error: `${tool} needs a path ending in ${list}.` };
	const lower = path.toLowerCase();
	const ext = exts.find((e) => lower.endsWith(`.${e}`));
	if (ext) return { path, ext };
	return { error: `${tool} writes ${list} files: end the path with one of those.${hint}` };
}

function bytesOut(bytes: Uint8Array): string {
	return Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength).toString('base64');
}

/** `${tool} failed: …`, as `toolInvokeError` words a builder's refusal. */
function failed(tool: string, e: unknown): { error: string } {
	return { error: invokeFailure(tool, e) };
}

async function document(
	req: OfficeRequest,
	choice: { path: string; ext: string },
	gif: ImageConverter
): Promise<OfficeBuilt> {
	const err = validateTextContent(req.args, req.tool);
	if (err) return { error: err };
	const options = documentOptions(req.args, req.locale);
	if ('error' in options) return { error: options.error };
	const content = req.args.content as string;
	try {
		if (choice.ext === 'pdf') {
			const pdf = await pdfFromMarkdown(req.workdir, content, options, gif);
			const notes = [missingNote(pdf.missing), landscapeNote(pdf.landscaped)].filter(Boolean);
			return { ...choice, bytes: bytesOut(pdf.bytes), pages: pdf.pages, notes };
		}
		const format = choice.ext as 'docx' | 'odt';
		const bytes = await officeFromMarkdown(req.workdir, content, format, options);
		return { ...choice, bytes: bytesOut(bytes), notes: [] };
	} catch (e) {
		return failed(req.tool, e);
	}
}

function spreadsheet(req: OfficeRequest, choice: { path: string; ext: string }): OfficeBuilt {
	const sheets = normalizeSheets(req.args.sheets);
	const err = validateSheets(sheets);
	if (err) return { error: err };
	return { ...choice, sheets, notes: [] };
}

async function slides(
	req: OfficeRequest,
	choice: { path: string; ext: string }
): Promise<OfficeBuilt> {
	const prepared = prepareSlides(req.args.slides);
	if (prepared.error) return { error: prepared.error };
	const deck = prepared.slides as Slide[];
	const theme = normalizeTheme(req.args.theme);
	const orientation = normalizeOrientation(req.args.orientation);
	if (choice.ext === 'odp') {
		const odp = foldForOdp(deck);
		const dropped = theme === 'light' ? odp.dropped : [...odp.dropped, 'the theme was not used'];
		const notes = dropped.length > 0 ? [`.odp is plainer than .pptx: ${dropped.join('; ')}.`] : [];
		return { ...choice, slides: odp.slides, orientation, notes };
	}
	try {
		const images = await loadSlideImages(req.workdir, deck);
		const bytes = await buildPptx(deck, orientation, images, theme);
		return { ...choice, bytes: bytesOut(bytes), notes: [] };
	} catch (e) {
		return failed(req.tool, e);
	}
}

/** Build what `req` asks for, or say why not, in the window's words. */
export async function buildOffice(req: OfficeRequest, gif: ImageConverter): Promise<OfficeBuilt> {
	const choice = pickFormat(req.tool, req.args.path);
	if ('error' in choice) return choice;
	if (req.tool === 'fs_write_document') return document(req, choice, gif);
	if (req.tool === 'fs_write_spreadsheet') return spreadsheet(req, choice);
	return slides(req, choice);
}
