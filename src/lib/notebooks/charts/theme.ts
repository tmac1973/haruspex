/** Concrete chart colours: read from the app's CSS, or fixed for exports. */
import type { ChartTheme } from '#lib/notebooks/charts/types.ts';

/** The light theme as literals: exports are always on white paper. */
export const LIGHT_THEME: ChartTheme = {
	series: ['#2a78d6', '#eb6834', '#1baf7a', '#eda100', '#e87ba4', '#008300', '#6250d6', '#e34948'],
	text: '#1f1c17',
	muted: '#867f74',
	grid: '#e5e0d7',
	background: '#ffffff'
};

/** The first non-transparent background at or above `el`. */
function surfaceOf(el: Element): string | null {
	for (let e: Element | null = el; e; e = e.parentElement) {
		const bg = getComputedStyle(e).backgroundColor;
		if (bg && bg !== 'transparent' && !/^rgba\(.*,\s*0\)$/.test(bg)) return bg;
	}
	return null;
}

/** The theme `el` is drawn in, from `--chart-*` and the text tokens. */
export function themeFromCss(el: Element): ChartTheme {
	const css = getComputedStyle(el);
	const v = (name: string, fallback: string) => css.getPropertyValue(name).trim() || fallback;
	return {
		series: LIGHT_THEME.series.map((c, i) => v(`--chart-${i + 1}`, c)),
		text: v('--text-primary', LIGHT_THEME.text),
		muted: v('--text-muted', LIGHT_THEME.muted),
		grid: v('--border', LIGHT_THEME.grid),
		background: surfaceOf(el) ?? v('--bg-primary', LIGHT_THEME.background)
	};
}
