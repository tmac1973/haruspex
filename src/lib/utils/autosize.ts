/**
 * Fit a textarea's height to its text. Measuring means dropping it to its
 * `auto` height (one row) and reading `scrollHeight`, so its parent is held
 * at its height meanwhile: otherwise the layout around it shrinks and grows
 * back on every keystroke, and a scrolled transcript above it jumps.
 *
 * Each of those reads forces a layout of the page, which costs more the
 * longer the transcript beside the box. So when the text only gained
 * characters since the last fit, it can only have grown: one read says
 * whether it overflows, and only then is the height raised. Anything else
 * (a deletion, a replaced selection, a cleared box) measures afresh.
 *
 * `scrollHeight` counts the padding, so a content-box textarea is given it
 * less the padding, a border-box one plus its borders. `min-height` and
 * `max-height` in its CSS still apply.
 */
export function autosizeTextarea(el: HTMLTextAreaElement): void {
	const before = fitted.get(el);
	const text = el.value;
	fitted.set(el, text);
	if (before !== undefined && onlyInserted(before, text)) {
		if (el.scrollHeight <= el.clientHeight) return;
		setHeight(el, el.scrollHeight + adjustment(el));
		return;
	}
	const adjust = adjustment(el);
	const parent = el.parentElement;
	const held = parent?.style.minHeight ?? '';
	// Its computed height is in its own box-sizing, as min-height is.
	if (parent) parent.style.minHeight = getComputedStyle(parent).height;
	el.style.height = 'auto';
	el.style.height = `${el.scrollHeight + adjust}px`;
	if (parent) parent.style.minHeight = held;
}

/** The text each textarea had when it was last fitted. */
const fitted = new WeakMap<HTMLTextAreaElement, string>();

/** True when `after` is `before` with characters added in one place and none taken out. */
export function onlyInserted(before: string, after: string): boolean {
	if (after.length <= before.length) return false;
	let p = 0;
	while (p < before.length && before[p] === after[p]) p++;
	return after.endsWith(before.slice(p));
}

function adjustment(el: HTMLTextAreaElement): number {
	const style = getComputedStyle(el);
	const px = (v: string) => parseFloat(v) || 0;
	return style.boxSizing === 'border-box'
		? px(style.borderTopWidth) + px(style.borderBottomWidth)
		: -(px(style.paddingTop) + px(style.paddingBottom));
}

function setHeight(el: HTMLTextAreaElement, px: number): void {
	const h = `${px}px`;
	if (el.style.height !== h) el.style.height = h;
}
