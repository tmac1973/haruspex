/** As wide as a phone, where a list beside the page leaves it no room. The
 *  components' `@media (max-width: 720px)` rules start at the same width. */
export function isNarrowScreen(): boolean {
	return typeof matchMedia === 'function' && matchMedia('(max-width: 720px)').matches;
}
