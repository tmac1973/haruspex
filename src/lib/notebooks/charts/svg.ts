/**
 * A scene as an SVG string. Every text and attribute is escaped and nothing
 * refers outside the SVG, so the string is safe for `{@html}` and draws the
 * same on a canvas (for PNG exports).
 */
import type { Mark, Scene } from '#lib/notebooks/charts/types.ts';

export const FONT = 'system-ui, -apple-system, "Segoe UI", Roboto, sans-serif';

export function esc(s: string): string {
	return s
		.replace(/&/g, '&amp;')
		.replace(/</g, '&lt;')
		.replace(/>/g, '&gt;')
		.replace(/"/g, '&quot;')
		.replace(/'/g, '&#39;');
}

const num = (n: number) => (Number.isFinite(n) ? String(Math.round(n * 100) / 100) : '0');

function attrs(a: Record<string, string | number | undefined>): string {
	return Object.entries(a)
		.filter(([, v]) => v !== undefined)
		.map(([k, v]) => ` ${k}="${typeof v === 'number' ? num(v) : esc(v as string)}"`)
		.join('');
}

type Of<K extends Mark['kind']> = Extract<Mark, { kind: K }>;
const tipOf = (m: Mark) => (m.tip === undefined ? undefined : String(m.tip));

const DRAW: { [K in Mark['kind']]: (m: Of<K>) => string } = {
	rect: (m) =>
		`<rect${attrs({ x: m.x, y: m.y, width: m.width, height: m.height, fill: m.fill, 'data-tip': tipOf(m) })}/>`,
	circle: (m) =>
		`<circle${attrs({
			cx: m.cx,
			cy: m.cy,
			r: m.r,
			fill: m.fill,
			'fill-opacity': m.opacity,
			stroke: m.stroke,
			'stroke-width': m.stroke ? 2 : undefined,
			'data-tip': tipOf(m)
		})}/>`,
	path: (m) => {
		const stroked = m.stroke ? 'round' : undefined;
		return `<path${attrs({
			d: m.d,
			transform: m.at ? `translate(${num(m.at.x)} ${num(m.at.y)})` : undefined,
			fill: m.fill ?? 'none',
			stroke: m.stroke,
			'stroke-width': m.strokeWidth,
			'stroke-linejoin': stroked,
			'stroke-linecap': stroked,
			'data-tip': tipOf(m)
		})}/>`;
	},
	line: (m) =>
		`<line${attrs({
			x1: m.x1,
			y1: m.y1,
			x2: m.x2,
			y2: m.y2,
			stroke: m.stroke,
			'stroke-width': m.strokeWidth ?? 1,
			'stroke-dasharray': m.dash,
			'data-tip': tipOf(m)
		})}/>`,
	text: (m) =>
		`<text${attrs({
			x: m.x,
			y: m.y,
			fill: m.fill,
			'font-size': m.size ?? 11,
			'font-weight': m.weight === 'bold' ? 600 : undefined,
			'text-anchor': m.anchor ?? 'start',
			transform: m.rotate ? `rotate(${num(m.rotate)} ${num(m.x)} ${num(m.y)})` : undefined,
			'data-tip': tipOf(m)
		})}>${esc(m.text)}</text>`
};

function markSvg(m: Mark): string {
	return (DRAW[m.kind] as (m: Mark) => string)(m);
}

/** `scene` as a standalone SVG document. */
export function sceneToSvg(scene: Scene, label = 'Chart'): string {
	const head = attrs({
		xmlns: 'http://www.w3.org/2000/svg',
		viewBox: `0 0 ${num(scene.width)} ${num(scene.height)}`,
		width: scene.width,
		height: scene.height,
		role: 'img',
		'aria-label': label,
		'font-family': FONT
	});
	return `<svg${head}>${scene.marks.map(markSvg).join('')}</svg>`;
}
