/**
 * What changed since the last `check_3d` of the same file: parts added,
 * removed, moved or resized, the triangle count, the height and the clips.
 * The last check is kept as a snapshot by whoever runs the tool (core keeps
 * one per session or job run and path, `tools/check3d_history.rs`), and handed
 * back with the next call. "Nothing changed" is a signal too: an agent that
 * re-checks without editing is going round in circles.
 */
import type { AnimationClip, Mesh } from 'three';
import type { GlbReport, Vec3 } from '#lib/glb/report.ts';

/** A part: name, box centre and size (m), triangles. */
type SnapPart = [string, number, number, number, number, number, number, number];

export interface CheckSnapshot {
	v: 1;
	/** The scene's content hash (`sceneHash`): equal means nothing changed. */
	hash: string;
	triangles: number;
	height: number;
	size: Vec3;
	/** At most `SNAPSHOT_PARTS`. */
	parts: SnapPart[];
	clips: string[];
}

/** A snapshot keeps at most this many parts, so it stays small. */
export const SNAPSHOT_PARTS = 200;
/** At most this many names in each list of the diff. */
const NAMES = 8;

const round = (x: number) => Math.round(x * 1e4) / 1e4;

/** The parts of a report worth comparing, rounded to a tenth of a millimetre. */
export function snapshotOf(r: GlbReport): CheckSnapshot {
	return {
		v: 1,
		hash: r.hash,
		triangles: r.triangles,
		height: round(r.height),
		size: r.bounds.size.map(round) as Vec3,
		parts: r.parts.slice(0, SNAPSHOT_PARTS).map((p) => {
			const c = [0, 1, 2].map((i) => round((p.min[i] + p.max[i]) / 2));
			const s = [0, 1, 2].map((i) => round(p.max[i] - p.min[i]));
			return [p.name, c[0], c[1], c[2], s[0], s[1], s[2], p.triangles];
		}),
		clips: r.animations.map((a) => a.name)
	};
}

const isNum = (x: unknown) => typeof x === 'number' && Number.isFinite(x);

/** A snapshot handed back by the host, or null when it isn't one. */
export function parseSnapshot(v: unknown): CheckSnapshot | null {
	if (!v || typeof v !== 'object') return null;
	const s = v as Partial<CheckSnapshot>;
	const partOk = (p: unknown) =>
		Array.isArray(p) && p.length === 8 && typeof p[0] === 'string' && p.slice(1).every(isNum);
	if (s.v !== 1 || typeof s.hash !== 'string' || !isNum(s.triangles) || !isNum(s.height))
		return null;
	if (!Array.isArray(s.size) || s.size.length !== 3 || !s.size.every(isNum)) return null;
	if (!Array.isArray(s.parts) || !s.parts.every(partOk)) return null;
	if (!Array.isArray(s.clips) || !s.clips.every((c) => typeof c === 'string')) return null;
	return s as CheckSnapshot;
}

function list(names: string[]): string {
	const shown = names.slice(0, NAMES).join(', ');
	return names.length > NAMES ? `${shown} and ${names.length - NAMES} more` : shown;
}

const length = (m: number) => (m >= 1 ? `${m.toFixed(2)} m` : `${Math.round(m * 100)} cm`);

/** Parts by name, each name's parts in order: so two `(unnamed 3)` still pair up. */
function byName(parts: SnapPart[]): Map<string, SnapPart[]> {
	const out = new Map<string, SnapPart[]>();
	for (const p of parts) out.set(p[0], [...(out.get(p[0]) ?? []), p]);
	return out;
}

interface PartChanges {
	added: string[];
	removed: string[];
	moved: string[];
	resized: string[];
}

function partChanges(before: SnapPart[], after: SnapPart[], tol: number): PartChanges {
	const out: PartChanges = { added: [], removed: [], moved: [], resized: [] };
	const old = byName(before);
	for (const [name, now] of byName(after)) {
		const was = old.get(name) ?? [];
		now.forEach((p, k) => {
			const q = was[k];
			if (!q) return void out.added.push(name);
			const move = Math.hypot(p[1] - q[1], p[2] - q[2], p[3] - q[3]);
			const grow = Math.max(...([4, 5, 6] as const).map((i) => Math.abs(p[i] - q[i])));
			if (move > tol) out.moved.push(`${name} (${length(move)})`);
			if (grow > tol || p[7] !== q[7]) out.resized.push(name);
		});
		if (was.length > now.length) out.removed.push(...was.slice(now.length).map(() => name));
		old.delete(name);
	}
	for (const [name, was] of old) out.removed.push(...was.map(() => name));
	return out;
}

/** FNV-1a over 32-bit words. */
class Fnv {
	private h = 0x811c9dc5;
	word(x: number) {
		this.h = Math.imul(this.h ^ (x | 0), 0x01000193) >>> 0;
	}
	num(x: number) {
		this.word(Math.round(x * 1e5));
	}
	text(s: string) {
		for (let i = 0; i < s.length; i++) this.word(s.charCodeAt(i));
	}
	get hex() {
		return this.h.toString(16).padStart(8, '0');
	}
}

/**
 * A hash of what a check sees: each mesh's vertices, faces and place, the
 * materials (as `materials` describes them) and every clip's keys. Two
 * checks with the same hash saw the same model.
 */
export function sceneHash(meshes: Mesh[], clips: AnimationClip[], materials: string): string {
	const h = new Fnv();
	for (const mesh of meshes) {
		h.text(mesh.name);
		mesh.matrixWorld.elements.forEach((x) => h.num(x));
		const pos = mesh.geometry.getAttribute('position');
		const values = (pos?.array ?? []) as ArrayLike<number>;
		for (let i = 0; i < values.length; i++) h.num(values[i]);
		const index = mesh.geometry.index?.array ?? [];
		for (let i = 0; i < index.length; i++) h.word(index[i]);
	}
	h.text(materials);
	for (const clip of clips) {
		h.text(clip.name);
		h.num(clip.duration);
		for (const track of clip.tracks) {
			h.text(track.name);
			for (const t of track.times) h.num(t);
			for (const v of track.values) h.num(v);
		}
	}
	return h.hex;
}

/** One line on what changed between two checks of the same file. */
export function diffLine(before: CheckSnapshot, after: CheckSnapshot): string {
	if (before.hash === after.hash) return 'Nothing changed since the last check.';
	const tol = Math.max(1e-4, Math.max(...after.size) * 0.001);
	const parts = partChanges(before.parts, after.parts, tol);
	const bits: string[] = [];
	if (parts.added.length) bits.push(`added ${list(parts.added)}`);
	if (parts.removed.length) bits.push(`removed ${list(parts.removed)}`);
	if (parts.moved.length) bits.push(`moved ${list(parts.moved)}`);
	if (parts.resized.length) bits.push(`resized or reshaped ${list(parts.resized)}`);
	if (before.triangles !== after.triangles) {
		bits.push(`triangles ${before.triangles} → ${after.triangles}`);
	}
	if (Math.abs(before.height - after.height) > tol) {
		bits.push(`height ${before.height.toFixed(2)} → ${after.height.toFixed(2)} m`);
	}
	const clipsAdded = after.clips.filter((c) => !before.clips.includes(c));
	const clipsGone = before.clips.filter((c) => !after.clips.includes(c));
	if (clipsAdded.length) bits.push(`clips added ${list(clipsAdded)}`);
	if (clipsGone.length) bits.push(`clips removed ${list(clipsGone)}`);
	return bits.length
		? `Since the last check: ${bits.join('; ')}.`
		: 'Since the last check: no part added, removed, moved or resized; the change is in shapes, materials or clip keys.';
}
