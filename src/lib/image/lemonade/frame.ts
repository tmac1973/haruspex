/**
 * An edit held to a mask, as Lemonade can make it. sd-server's edits route
 * takes every picture as a reference and sets no start image, so a mask sent
 * with them keeps nothing outside it: the area comes back as a scene of its
 * own, which the paste-back then cuts in with hard edges. So the mask is not
 * sent. The canvas is cut down to the window around the mask, asked for at
 * the whole picture's pixel count, and the answer is laid back over the
 * canvas before `edit_image` pastes it through the mask.
 *
 * The same steps as services' `image_lemonade.rs` (core's
 * `image_ops::mask::{edit_window, window_size}`), on the window's canvas.
 */
import { readCachedImage } from '#lib/image/bytes.ts';
import type { ImageEdit, ImageInput } from '#lib/image/types.ts';

/** A rectangle of the canvas, in pixels. */
export interface EditWindow {
	x: number;
	y: number;
	width: number;
	height: number;
}

/** Context kept around the mask's box on each side, as a share of the box. */
const WINDOW_MARGIN = 0.5;
/** The least margin, in pixels, for a small box. */
const WINDOW_MIN_MARGIN = 32;

/**
 * The box around every pixel the mask lets change (`values`: one per pixel,
 * 0–255), grown on each side, inside the picture; null when nothing may change.
 */
export function editWindow(
	values: ArrayLike<number>,
	width: number,
	height: number
): EditWindow | null {
	let [l, t, r, b] = [width, height, 0, 0];
	for (let y = 0; y < height; y++) {
		for (let x = 0; x < width; x++) {
			if (values[y * width + x] > 0) {
				l = Math.min(l, x);
				t = Math.min(t, y);
				r = Math.max(r, x + 1);
				b = Math.max(b, y + 1);
			}
		}
	}
	if (r <= l || b <= t) return null;
	const margin = (side: number) => Math.max(Math.round(side * WINDOW_MARGIN), WINDOW_MIN_MARGIN);
	const [mx, my] = [margin(r - l), margin(b - t)];
	const [x, y] = [Math.max(0, l - mx), Math.max(0, t - my)];
	return { x, y, width: Math.min(width, r + mx) - x, height: Math.min(height, b + my) - y };
}

/**
 * The size to ask for: the window's shape with as many pixels as `budget`
 * (what the whole picture would have been asked for), each side a multiple
 * of 16 and at least 256.
 */
export function windowSize(w: EditWindow, budget: [number, number]): [number, number] {
	const scale = Math.sqrt((budget[0] * budget[1]) / (w.width * w.height));
	const side = (v: number) => Math.max(Math.round((v * scale) / 16) * 16, 256);
	return [side(w.width), side(w.height)];
}

async function bitmapOf(input: ImageInput | Uint8Array): Promise<ImageBitmap> {
	const bytes =
		input instanceof Uint8Array
			? input
			: 'hash' in input
				? await readCachedImage(input.hash)
				: new Uint8Array(input.bytes);
	return createImageBitmap(new Blob([bytes as BlobPart]));
}

function canvasOf(width: number, height: number): [HTMLCanvasElement, CanvasRenderingContext2D] {
	const canvas = document.createElement('canvas');
	canvas.width = width;
	canvas.height = height;
	const ctx = canvas.getContext('2d');
	if (!ctx) throw new Error('No 2D canvas to frame the edit on.');
	return [canvas, ctx];
}

async function pngOf(canvas: HTMLCanvasElement): Promise<Uint8Array> {
	const blob = await new Promise<Blob | null>((ok) => canvas.toBlob(ok, 'image/png'));
	if (!blob) throw new Error('Could not encode the framed edit.');
	return new Uint8Array(await blob.arrayBuffer());
}

export interface FramedEdit {
	/** The edit to send: the window in place of the first picture, no mask. */
	edit: ImageEdit;
	width: number;
	height: number;
	/** Lemonade's answer laid back over the whole canvas, as PNG. */
	place(answer: Uint8Array): Promise<Uint8Array>;
}

/**
 * `edit` framed for Lemonade: the window around its mask, or the whole
 * picture with no mask when the mask lets nothing change. Null when it has
 * no mask.
 */
export async function frameMaskedEdit(
	edit: ImageEdit,
	budget: [number, number]
): Promise<FramedEdit | null> {
	if (!edit.mask || edit.images.length === 0) return null;
	const unmasked: ImageEdit = { images: edit.images };
	const [picture, held] = await Promise.all([bitmapOf(edit.images[0]), bitmapOf(edit.mask)]);
	const { width: w, height: h } = picture;
	const [, maskCtx] = canvasOf(w, h);
	maskCtx.drawImage(held, 0, 0, w, h);
	const rgba = maskCtx.getImageData(0, 0, w, h).data;
	const reds = new Uint8Array(w * h);
	for (let i = 0; i < reds.length; i++) reds[i] = rgba[i * 4];
	const win = editWindow(reds, w, h);
	if (!win) return { edit: unmasked, width: budget[0], height: budget[1], place: async (a) => a };

	const [cropCanvas, cropCtx] = canvasOf(win.width, win.height);
	cropCtx.drawImage(picture, win.x, win.y, win.width, win.height, 0, 0, win.width, win.height);
	const crop = await pngOf(cropCanvas);
	const [width, height] = windowSize(win, budget);
	return {
		edit: {
			images: [{ name: edit.images[0].name, bytes: Array.from(crop) }, ...edit.images.slice(1)]
		},
		width,
		height,
		async place(answer) {
			const back = await bitmapOf(answer);
			const [out, ctx] = canvasOf(w, h);
			ctx.drawImage(picture, 0, 0);
			ctx.imageSmoothingQuality = 'high';
			ctx.drawImage(back, win.x, win.y, win.width, win.height);
			return pngOf(out);
		}
	};
}
