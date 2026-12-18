/**
 * A mesh's shape as edges see it: which are open (boundary) or shared by too
 * many faces (non-manifold), and the signed volume they close. Split out of
 * `report.ts`, which re-exports it.
 */
import type { BufferGeometry } from 'three';

function triangleCount(geo: BufferGeometry): number {
	const pos = geo.getAttribute('position');
	return Math.floor((geo.index ? geo.index.count : (pos?.count ?? 0)) / 3);
}

export interface MeshShape {
	/** Edges only one face uses. */
	boundary: number;
	/** Edges three or more faces share. */
	nonManifold: number;
	volume: number;
}

/**
 * Boundary and non-manifold edges and signed volume of a mesh's triangles,
 * after welding its vertices by position: a GLB splits vertices at UV and
 * normal seams, so without the weld nearly every mesh would look open.
 */
export function meshShape(geo: BufferGeometry, weld: number): MeshShape {
	const pos = geo.getAttribute('position');
	if (!pos) return { boundary: 0, nonManifold: 0, volume: 0 };
	const ids = new Map<string, number>();
	const welded: number[] = [];
	for (let i = 0; i < pos.count; i++) {
		const key = `${Math.round(pos.getX(i) / weld)},${Math.round(pos.getY(i) / weld)},${Math.round(pos.getZ(i) / weld)}`;
		let id = ids.get(key);
		if (id === undefined) {
			id = ids.size;
			ids.set(key, id);
		}
		welded.push(id);
	}
	const index = geo.index;
	const tris = triangleCount(geo);
	const edges = new Map<string, number>();
	let volume = 0;
	for (let t = 0; t < tris; t++) {
		const v = [0, 1, 2].map((k) => (index ? index.getX(t * 3 + k) : t * 3 + k));
		const [a, b, c] = v;
		volume +=
			(pos.getX(a) * (pos.getY(b) * pos.getZ(c) - pos.getZ(b) * pos.getY(c)) -
				pos.getY(a) * (pos.getX(b) * pos.getZ(c) - pos.getZ(b) * pos.getX(c)) +
				pos.getZ(a) * (pos.getX(b) * pos.getY(c) - pos.getY(b) * pos.getX(c))) /
			6;
		const w = v.map((i) => welded[i]);
		for (const [p, q] of [
			[w[0], w[1]],
			[w[1], w[2]],
			[w[2], w[0]]
		]) {
			if (p === q) continue;
			const key = p < q ? `${p}-${q}` : `${q}-${p}`;
			edges.set(key, (edges.get(key) ?? 0) + 1);
		}
	}
	let boundary = 0;
	let nonManifold = 0;
	for (const n of edges.values()) {
		if (n === 1) boundary++;
		else if (n > 2) nonManifold++;
	}
	return { boundary, nonManifold, volume };
}
