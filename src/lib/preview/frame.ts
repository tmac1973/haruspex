/**
 * Where a preview window's page is, for `preview_frame`: the iframe's
 * rectangle clipped to the stage it scrolls in, in the window's CSS pixels.
 */

export interface FrameRect {
	x: number;
	y: number;
	width: number;
	height: number;
}

type Box = Pick<DOMRect, 'left' | 'top' | 'right' | 'bottom'>;

/** The part of `frame` that `stage` shows; empty when none of it is. */
export function visibleFrame(frame: Box, stage: Box): FrameRect {
	const left = Math.max(frame.left, stage.left);
	const top = Math.max(frame.top, stage.top);
	const right = Math.min(frame.right, stage.right);
	const bottom = Math.min(frame.bottom, stage.bottom);
	return {
		x: left,
		y: top,
		width: Math.max(0, right - left),
		height: Math.max(0, bottom - top)
	};
}
