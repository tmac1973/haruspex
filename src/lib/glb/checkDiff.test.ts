import { describe, expect, it } from 'vitest';
import * as THREE from 'three';
import { diffLine, parseSnapshot, snapshotOf } from './checkDiff';
import { inspectGlb } from './report';

const mat = new THREE.MeshStandardMaterial({ name: 'Skin', color: 0xa62821 });

function scene(edit: (parts: Record<string, THREE.Mesh>) => void = () => {}, clips: string[] = []) {
	const parts: Record<string, THREE.Mesh> = {};
	const g = new THREE.Group();
	for (const [name, y] of [
		['Body', 0.5],
		['Head', 1.25]
	] as const) {
		const m = new THREE.Mesh(new THREE.BoxGeometry(0.5, 0.5, 0.5), mat.clone());
		m.name = name;
		m.position.y = y;
		parts[name] = m;
		g.add(m);
	}
	edit(parts);
	const g2 = parts.Body.parent ?? g;
	const animations = clips.map(
		(n) =>
			new THREE.AnimationClip(n, 1, [
				new THREE.NumberKeyframeTrack('Body.position[y]', [0, 1], [0.5, 0.6])
			])
	);
	return snapshotOf(inspectGlb(THREE, { scene: g2 as THREE.Group, animations }));
}

describe('diffLine', () => {
	it('says nothing changed for the same model', () => {
		expect(diffLine(scene(), scene())).toBe('Nothing changed since the last check.');
	});

	it('names parts added, removed, moved and resized, and the new counts', () => {
		const after = scene((p) => {
			p.Head.position.y = 1.5;
			p.Body.scale.set(1, 1.2, 1);
			const tail = new THREE.Mesh(new THREE.ConeGeometry(0.05, 0.3), mat);
			tail.name = 'Tail';
			tail.position.set(0, 0.5, -0.3);
			p.Body.parent?.add(tail);
		});
		const line = diffLine(scene(), after);
		expect(line).toMatch(/^Since the last check: added Tail; moved Head \(25 cm\)/);
		expect(line).toContain('resized or reshaped Body');
		expect(line).toMatch(/triangles 24 → \d+/);
		expect(line).toContain('height 1.25 → 1.55 m');
	});

	it('names a part removed, and clips added and removed', () => {
		const before = scene(() => {}, ['Idle']);
		const after = scene((p) => p.Head.removeFromParent(), ['Walk']);
		const line = diffLine(before, after);
		expect(line).toContain('removed Head');
		expect(line).toContain('clips added Walk; clips removed Idle');
	});

	it('says when the change is one no part shows: a colour', () => {
		const after = scene((p) => (p.Head.material as THREE.MeshStandardMaterial).color.set(0x00ff00));
		expect(diffLine(scene(), after)).toBe(
			'Since the last check: no part added, removed, moved or resized; the change is in shapes, materials or clip keys.'
		);
	});
});

describe('parseSnapshot', () => {
	it('takes back what snapshotOf gave, through JSON', () => {
		const s = scene();
		expect(parseSnapshot(JSON.parse(JSON.stringify(s)))).toEqual(s);
	});

	it('refuses anything else', () => {
		expect(parseSnapshot(null)).toBeNull();
		expect(parseSnapshot({ v: 2 })).toBeNull();
		expect(parseSnapshot({ ...scene(), parts: [['Body', 'x']] })).toBeNull();
	});
});
