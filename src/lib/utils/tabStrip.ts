/**
 * Shared interactions for horizontal scrollable tab strips (CodeTabStrip,
 * ShellTabStrip): keeping the active tab visible, translating a vertical mouse
 * wheel into horizontal scroll, and tablist keyboard navigation.
 */

const TAB_NAV_KEYS = new Set(['ArrowLeft', 'ArrowRight', 'Home', 'End']);

/** Scroll the tab matching `[attr="id"]` into view inside `scroller`. */
export function scrollTabIntoView(
	scroller: HTMLElement | undefined,
	attr: string,
	id: string | null | undefined
): void {
	const tab = scroller?.querySelector<HTMLElement>(`[${attr}="${CSS.escape(id ?? '')}"]`);
	tab?.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
}

/**
 * Translate a plain vertical mouse wheel into sideways scroll when the strip
 * overflows. Non-passive so the page doesn't also consume the wheel event.
 */
export function attachHorizontalWheel(el: HTMLElement): () => void {
	const onWheel = (event: WheelEvent) => {
		if (event.deltaX !== 0 || event.deltaY === 0) return;
		if (el.scrollWidth <= el.clientWidth) return;
		event.preventDefault();
		el.scrollLeft += event.deltaY;
	};
	el.addEventListener('wheel', onWheel, { passive: false });
	return () => el.removeEventListener('wheel', onWheel);
}

/**
 * Keyboard navigation for a tab element inside a `role="tablist"`: Enter/Space
 * activates the tab; ← → Home End move focus along `[role="tab"]` siblings.
 */
export function handleTabKeydown(
	event: KeyboardEvent,
	scroller: HTMLElement | undefined,
	onActivate: () => void
): void {
	if (event.key === 'Enter' || event.key === ' ') {
		event.preventDefault();
		onActivate();
		return;
	}
	if (!TAB_NAV_KEYS.has(event.key)) return;
	const tabs = [...(scroller?.querySelectorAll<HTMLElement>('[role="tab"]') ?? [])];
	const at = tabs.indexOf(event.currentTarget as HTMLElement);
	const to =
		event.key === 'ArrowRight'
			? Math.min(at + 1, tabs.length - 1)
			: event.key === 'ArrowLeft'
				? Math.max(at - 1, 0)
				: event.key === 'Home'
					? 0
					: tabs.length - 1;
	event.preventDefault();
	tabs[to]?.focus();
}
