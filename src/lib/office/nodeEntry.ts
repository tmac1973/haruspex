/**
 * The office builder core runs in the bundled Node when no window is open
 * (`src-tauri/crates/haruspex-services/src/host_tools/office.rs`). It reads
 * one request, builds the file as the window would (`build.ts`), sends it
 * back and exits. Bundled to
 * `static/helpers/office-builder.mjs` by `scripts/build-office-builder.mjs`.
 */
import { buildOffice, type OfficeRequest } from '#lib/office/build.ts';
import { call, readRequest, send } from '#lib/office/nodeHost.ts';
import { imageDimensions } from '#lib/slides/images.ts';
import type { SlideImage } from '#lib/slides/types.ts';
import { errMessage } from '#lib/utils/error.ts';

/** A GIF as a PNG, made by Rust: Node has no canvas. Its first frame. */
async function gifToPng(image: SlideImage): Promise<SlideImage> {
	const bytes = await call('gif_to_png', { bytes: Buffer.from(image.bytes).toString('base64') });
	const size = imageDimensions(bytes, 'image/png');
	if (!size) throw new Error('A GIF in the document could not be converted to PNG.');
	return { mime: 'image/png', bytes, ...size };
}

async function main(): Promise<void> {
	const req = (await readRequest()) as OfficeRequest;
	const locale = req.locale ?? Intl.DateTimeFormat().resolvedOptions().locale;
	try {
		await send({ done: await buildOffice({ ...req, locale }, gifToPng) });
	} catch (e) {
		await send({ done: { error: `${req.tool} failed: ${errMessage(e)}` } });
	}
	process.exit(0);
}

void main();
