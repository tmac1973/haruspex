import * as THREE from 'three';
import { describe, expect, it } from 'vitest';
import { inspectObject3d } from './inspectObject';

describe('inspectObject3d (native Three.js)', () => {
	it('inspects a live Object3D with native materials without glTF export or unnamed-material warnings', () => {
		const group = new THREE.Group();
		const toon = new THREE.Mesh(
			new THREE.BoxGeometry(1, 2, 1),
			new THREE.MeshToonMaterial({ color: 0x33aa66 })
		);
		toon.name = 'Body';
		toon.position.y = 1;
		const shader = new THREE.Mesh(
			new THREE.SphereGeometry(0.4, 8, 8),
			new THREE.ShaderMaterial({
				vertexShader: 'void main() { gl_Position = vec4(0.0); }',
				fragmentShader: 'void main() { gl_FragColor = vec4(1.0); }'
			})
		);
		shader.name = 'Aura';
		shader.position.y = 2;
		group.add(toon, shader);

		const res = inspectObject3d(THREE, { scene: group, animations: [] }, { native: true });
		if ('problems' in res) throw new Error(res.problems.join('\n'));
		expect(res.report.meshes).toBe(2);
		expect(res.report.height).toBeCloseTo(2.4, 1);
		expect(res.text).toContain('2 meshes');
		// Native mode skips the external-engine unnamed-material warning.
		expect(res.report.warnings.some((w) => w.includes('no name'))).toBe(false);
	});

	it('accepts non-mesh renderables (Points / LineSegments) in native mode', () => {
		const geo = new THREE.BufferGeometry().setFromPoints([
			new THREE.Vector3(0, 0, 0),
			new THREE.Vector3(1, 1, 1)
		]);
		const pts = new THREE.Points(geo, new THREE.PointsMaterial({ color: 0xffffff }));
		pts.name = 'Sparks';

		const nativeRes = inspectObject3d(THREE, { scene: pts, animations: [] }, { native: true });
		expect('problems' in nativeRes).toBe(false);

		const glbRes = inspectObject3d(THREE, { scene: pts, animations: [] }, { native: false });
		expect('problems' in glbRes && glbRes.problems).toContain('The GLB has no meshes.');
	});

	it('reports missing clip with object wording in native mode', () => {
		const mesh = new THREE.Mesh(new THREE.BoxGeometry(1, 1, 1), new THREE.MeshStandardMaterial());
		const res = inspectObject3d(
			THREE,
			{ scene: mesh, animations: [] },
			{ native: true, clip: 'Walk' }
		);
		expect(res).toEqual({
			problems: ['No clip named Walk. The object has no clips.'],
			argument: 'clip'
		});
	});
});
