/** A phone or a tablet: it is worked with a finger, so nothing there is right-clicked. */
export function isTouchScreen(): boolean {
	return typeof matchMedia === 'function' && matchMedia('(pointer: coarse)').matches;
}
