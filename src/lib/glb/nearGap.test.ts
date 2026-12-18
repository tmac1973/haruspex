import { describe, expect, it } from 'vitest';
import * as THREE from 'three';
import { inspectGlb } from './report';

const mat = new THREE.MeshStandardMaterial({ name: 'Skin' });

function mesh(name: string, geo: THREE.BufferGeometry, x: number, y: number, z = 0) {
	const m = new THREE.Mesh(geo, mat);
	m.name = name;
	m.position.set(x, y, z);
	return m;
}

/** A 1 m body on a leg, and an arm `gap` metres off its right side. */
function figure(gap: number) {
	const g = new THREE.Group();
	g.add(
		mesh('Body', new THREE.BoxGeometry(0.4, 0.6, 0.3), 0, 0.7),
		mesh('Leg', new THREE.BoxGeometry(0.15, 0.4, 0.15), 0, 0.2),
		mesh('Arm', new THREE.BoxGeometry(0.1, 0.5, 0.1), 0.25 + gap, 0.75)
	);
	return inspectGlb(THREE, { scene: g, animations: [] });
}

describe('near gaps', () => {
	it('flags a part that misses another by a few millimetres, though its box overlaps', () => {
		const r = figure(0.003);
		expect(r.floating).toEqual([]);
		expect(r.nearGaps).toHaveLength(1);
		expect(r.nearGaps[0]).toMatchObject({ part: 'Arm', other: 'Body' });
		expect(r.nearGaps[0].gap).toBeCloseTo(0.003, 4);
	});

	it('passes parts that touch, or sink into each other', () => {
		expect(figure(0).nearGaps).toEqual([]);
		expect(figure(-0.02).nearGaps).toEqual([]);
	});

	it('leaves a part past the near-gap range to the floating check', () => {
		const r = figure(0.05);
		expect(r.nearGaps).toEqual([]);
		expect(r.floating).toContain('Arm');
	});

	it('sees a small part resting on a big face, where no corner meets a corner', () => {
		const resting = (lift: number) => {
			const g = new THREE.Group();
			g.add(
				mesh('Table', new THREE.BoxGeometry(1, 0.1, 1), 0, 0.05),
				mesh('Cup', new THREE.CylinderGeometry(0.04, 0.04, 0.1, 12), 0, 0.15 + lift)
			);
			return inspectGlb(THREE, { scene: g, animations: [] }).nearGaps;
		};
		expect(resting(0)).toEqual([]);
		expect(resting(0.004)).toMatchObject([{ part: 'Table', other: 'Cup' }]);
	});

	it('counts a stick through a sheet as touching', () => {
		const g = new THREE.Group();
		const flag = mesh('Flag', new THREE.PlaneGeometry(0.6, 0.4), 0, 1);
		g.add(flag, mesh('Pole', new THREE.CylinderGeometry(0.02, 0.02, 2, 8), 0, 1));
		expect(inspectGlb(THREE, { scene: g, animations: [] }).nearGaps).toEqual([]);
	});
});
