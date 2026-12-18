/**
 * Near gaps: a part that touches no other part, yet misses one by a hair. Its
 * box overlaps the other's, so the floating check (boxes only) passes it, and
 * on the render sheet it looks attached. Here the parts' surfaces are
 * measured: a part's vertices against the other's triangles, both ways.
 */
import type { Mesh } from 'three';
import type { Three } from '#lib/glb/load.ts';
import type { PartInfo, Vec3 } from '#lib/glb/report.ts';

/** Surfaces closer than this share of the asset's largest dimension touch. */
export const CONTACT_TOLERANCE = 0.0005;
/** A gap up to this share of the largest dimension is a near gap; past it, the parts are apart. */
export const NEAR_GAP = 0.01;
/** At most this many vertices of a part are measured against another. */
const SAMPLES = 400;
/** Point-to-triangle tests a whole check may spend before it gives up. */
const BUDGET = 8_000_000;

export interface NearGap {
	part: string;
	/** The part it nearly touches. */
	other: string;
	/** How far apart their surfaces are (m). */
	gap: number;
}

/** A mesh's triangles in world space, flat: nine numbers each. */
interface Surface {
	tris: Float32Array;
	/** The mesh's vertices in world space, flat: three numbers each. */
	verts: Float32Array;
	/** Whether a vertex behind it is inside it, not just behind a sheet. */
	closed: boolean;
}

function surfaceOf(THREE: Three, mesh: Mesh, closed: boolean): Surface {
	const geo = mesh.geometry;
	const pos = geo.getAttribute('position');
	const v = new THREE.Vector3();
	const count = pos?.count ?? 0;
	const verts = new Float32Array(count * 3);
	for (let i = 0; i < count; i++) {
		v.fromBufferAttribute(pos, i).applyMatrix4(mesh.matrixWorld);
		verts.set([v.x, v.y, v.z], i * 3);
	}
	const index = geo.index;
	const n = Math.floor((index ? index.count : count) / 3);
	const tris = new Float32Array(n * 9);
	for (let t = 0; t < n; t++) {
		for (let k = 0; k < 3; k++) {
			const i = index ? index.getX(t * 3 + k) : t * 3 + k;
			tris.set(verts.subarray(i * 3, i * 3 + 3), t * 9 + k * 3);
		}
	}
	return { tris, verts, closed };
}

function boxesWithin(a: PartInfo, b: PartInfo, d: number): boolean {
	for (let i = 0; i < 3; i++) {
		if (a.max[i] + d < b.min[i] || b.max[i] + d < a.min[i]) return false;
	}
	return true;
}

const inBox = (p: Vec3, b: PartInfo, d: number) =>
	p.every((x, i) => x >= b.min[i] - d && x <= b.max[i] + d);

/** Work left for this check; `spend` says whether there was enough. */
class Budget {
	constructor(private left = BUDGET) {}
	spend(n: number): boolean {
		this.left -= n;
		return this.left >= 0;
	}
}

/**
 * How far `from`'s vertices near `to` sit from `to`'s surface: 0 when one is
 * on it or inside it, Infinity when none is within `reach`, null when the
 * budget ran out.
 */
function oneWay(
	THREE: Three,
	from: Surface,
	to: Surface,
	toBox: PartInfo,
	reach: number,
	budget: Budget
): number | null {
	const near: Vec3[] = [];
	for (let i = 0; i < from.verts.length; i += 3) {
		const p: Vec3 = [from.verts[i], from.verts[i + 1], from.verts[i + 2]];
		if (inBox(p, toBox, reach)) near.push(p);
	}
	if (!near.length) return Infinity;
	const step = Math.max(1, Math.ceil(near.length / SAMPLES));
	const tri = new THREE.Triangle();
	const [p, c, n] = [new THREE.Vector3(), new THREE.Vector3(), new THREE.Vector3()];
	let best = Infinity;
	for (let s = 0; s < near.length; s += step) {
		if (!budget.spend(to.tris.length / 9)) return null;
		p.set(...near[s]);
		let d = Infinity;
		let outward = -Infinity;
		for (let t = 0; t < to.tris.length; t += 9) {
			const q = to.tris;
			tri.a.set(q[t], q[t + 1], q[t + 2]);
			tri.b.set(q[t + 3], q[t + 4], q[t + 5]);
			tri.c.set(q[t + 6], q[t + 7], q[t + 8]);
			tri.closestPointToPoint(p, c);
			const dist = c.distanceTo(p);
			if (dist > d + 1e-9) continue;
			tri.getNormal(n);
			const dot = c.sub(p).negate().dot(n);
			// Ties (an edge two faces share): the face it is most outside of.
			outward = dist < d - 1e-9 ? dot : Math.max(outward, dot);
			d = Math.min(d, dist);
		}
		// Behind the nearest face: inside a closed part, or through a sheet.
		const inside = outward < 0 && (to.closed || d <= reach);
		if (inside) return 0;
		best = Math.min(best, d);
	}
	return best;
}

/** The gap between two parts' surfaces, or null when the budget ran out. */
function gapBetween(
	THREE: Three,
	a: [Surface, PartInfo],
	b: [Surface, PartInfo],
	reach: number,
	budget: Budget
): number | null {
	const ab = oneWay(THREE, a[0], b[0], b[1], reach, budget);
	if (ab === null || ab === 0) return ab;
	const ba = oneWay(THREE, b[0], a[0], a[1], reach, budget);
	return ba === null ? null : Math.min(ab, ba);
}

/**
 * The part `i` nearly touches, the nearest first: 'touches' when it touches
 * one, null when the budget ran out (`gap` says null), and a gap of Infinity
 * when nothing is near.
 */
function nearestOf(
	i: number,
	parts: PartInfo[],
	reach: number,
	touch: number,
	gap: (i: number, j: number) => number | null
): { j: number; gap: number } | 'touches' | null {
	let nearest = { j: -1, gap: Infinity };
	for (let j = 0; j < parts.length; j++) {
		if (j === i || !boxesWithin(parts[i], parts[j], reach)) continue;
		const g = gap(i, j);
		if (g === null) return null;
		if (g <= touch) return 'touches';
		if (g < nearest.gap) nearest = { j, gap: g };
	}
	return nearest;
}

/**
 * Parts that touch no other part but come within `NEAR_GAP` of one, against
 * the asset's largest dimension `dim`. `skip` names parts already reported
 * as floating. `closed` says which meshes are closed. Empty when the asset
 * is too heavy to measure in time.
 */
export function nearGaps(
	THREE: Three,
	meshes: Mesh[],
	parts: PartInfo[],
	closed: boolean[],
	dim: number,
	skip: string[]
): NearGap[] {
	const reach = dim * NEAR_GAP;
	const touch = dim * CONTACT_TOLERANCE;
	const budget = new Budget();
	const surfaces = new Map<number, Surface>();
	const surface = (i: number) => {
		let s = surfaces.get(i);
		if (!s) surfaces.set(i, (s = surfaceOf(THREE, meshes[i], closed[i])));
		return s;
	};
	const gaps = new Map<string, number | null>();
	const gap = (i: number, j: number) => {
		const key = i < j ? `${i}:${j}` : `${j}:${i}`;
		if (!gaps.has(key)) {
			const pair = [surface(i), parts[i]] as [Surface, PartInfo];
			gaps.set(key, gapBetween(THREE, pair, [surface(j), parts[j]], reach, budget));
		}
		return gaps.get(key) ?? null;
	};
	const out: NearGap[] = [];
	for (let i = 0; i < parts.length; i++) {
		if (skip.includes(parts[i].name)) continue;
		const nearest = nearestOf(i, parts, reach, touch, gap);
		if (nearest === null) return [];
		if (nearest !== 'touches' && nearest.gap <= reach) {
			const [part, other] = [parts[i].name, parts[nearest.j].name];
			// Two parts that only nearly touch each other: one entry for the pair.
			if (!out.some((g) => g.part === other && g.other === part)) {
				out.push({ part, other, gap: nearest.gap });
			}
		}
	}
	return out;
}
