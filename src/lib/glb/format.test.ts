import { describe, expect, it } from 'vitest';
import * as THREE from 'three';
import { formatBrief, formatReport, MAX_REPORT_CHARS, watertightLine } from './format';
import { inspectGlb } from './report';

const skin = new THREE.MeshStandardMaterial({ name: 'Skin', color: 0xa62821 });

function box(name: string, x: number): THREE.Mesh {
	const mesh = new THREE.Mesh(new THREE.BoxGeometry(1, 1, 1), skin);
	mesh.name = name;
	mesh.position.set(x, 0.5, 0);
	return mesh;
}

describe('formatReport', () => {
	it('says size, parts, floating parts, materials and clips', () => {
		const g = new THREE.Group();
		g.add(box('Body', 0), box('Hat', 5));
		const clip = new THREE.AnimationClip('Idle', 2, [
			new THREE.NumberKeyframeTrack('Body.position[y]', [0, 2], [0.5, 0.6])
		]);
		const text = formatReport(inspectGlb(THREE, { scene: g, animations: [clip] }), {
			normalisedFrom: { min: [0, 0, 0], max: [2, 4, 2], size: [2, 4, 2] }
		});
		expect(text).toBe(
			[
				'Size: 6.00 × 1.00 × 1.00 m (x × y × z). Feet at y = 0.00; centre offset x 2.50, z 0.00. Normalised from 2.00 × 4.00 × 2.00 m.',
				'2 meshes, 24 triangles, 2 draw calls. Heaviest: Body 12, Hat 12.',
				'Watertight: all 2 meshes (no boundary or non-manifold edges).',
				'Floating (touch nothing): Body, Hat.',
				'Materials: Skin (Standard, #a62821).',
				'Animations: Idle 2.0 s (1 track).'
			].join('\n')
		);
	});

	it('stays short for a big asset', () => {
		const g = new THREE.Group();
		for (let i = 0; i < 60; i++) {
			// Open one-sided planes: one warning each.
			const m = new THREE.Mesh(new THREE.PlaneGeometry(1, 1), new THREE.MeshBasicMaterial());
			m.name = `Membrane_With_A_Long_Name_${i}`;
			m.position.x = i;
			g.add(m);
		}
		const text = formatReport(inspectGlb(THREE, { scene: g, animations: [] }));
		expect(text.length).toBeLessThanOrEqual(MAX_REPORT_CHARS);
		expect(text).toMatch(/and \d+ more warnings/);
	});

	it('puts clip lines in place of the clip list, then the detail', () => {
		const g = new THREE.Group();
		g.add(box('Body', 0));
		const r = inspectGlb(THREE, { scene: g, animations: [] });
		const text = formatReport(r, {
			clipLines: [
				'Clip checks (pass clip to see one moving):',
				'- Idle (2.00 s): no problems found.'
			],
			clipDetail: ['Clip Idle: 2.00 s, 1 tracks.'],
			clip: 'Idle'
		});
		expect(text.split('\n').slice(-3)).toEqual([
			'Clip checks (pass clip to see one moving):',
			'- Idle (2.00 s): no problems found.',
			'Clip Idle: 2.00 s, 1 tracks.'
		]);
		expect(text).not.toContain('No animation.');
	});

	it('drops clip lines first when too long, keeping the clip asked for', () => {
		const g = new THREE.Group();
		g.add(box('Body', 0));
		const r = inspectGlb(THREE, { scene: g, animations: [] });
		const lines = Array.from(
			{ length: 40 },
			(_, i) => `- Clip_${i} (1.00 s, 18 tracks, ends 1 cm from its start): ${'x'.repeat(60)}.`
		);
		const text = formatReport(r, {
			clipLines: ['Clip checks (pass clip to see one moving):', ...lines],
			clipDetail: ['Clip Clip_39: 1.00 s, 18 tracks.'],
			clip: 'Clip_39'
		});
		expect(text.length).toBeLessThanOrEqual(MAX_REPORT_CHARS);
		expect(text).toContain('Size: 1.00');
		expect(text).toContain('- Clip_39 (');
		expect(text).toMatch(/- and \d+ more clips \(pass clip to check one\)\./);
		expect(text.endsWith('Clip Clip_39: 1.00 s, 18 tracks.')).toBe(true);
	});

	it('names the meshes that are not watertight, with their edge counts', () => {
		const g = new THREE.Group();
		const sheet = new THREE.Mesh(new THREE.PlaneGeometry(1, 1), skin);
		sheet.name = 'Cape';
		g.add(box('Body', 0), sheet);
		const r = inspectGlb(THREE, { scene: g, animations: [] });
		expect(watertightLine(r)).toBe(
			'Watertight: 1 of 2 meshes. Open or non-manifold: Cape (4 boundary edges).'
		);
	});

	it('says near gaps in millimetres', () => {
		const g = new THREE.Group();
		const arm = box('Arm', 0);
		arm.position.set(1.003, 0.5, 0);
		g.add(box('Body', 0), arm);
		const text = formatReport(inspectGlb(THREE, { scene: g, animations: [] }));
		expect(text).toContain(
			'Near gaps (touch nothing, but look attached): Body misses Arm by 3.0 mm.'
		);
	});
});

describe('formatBrief', () => {
	it('puts a clean pass in two lines, with the clips by name', () => {
		const g = new THREE.Group();
		const head = box('Head', 0);
		head.position.y = 1.5;
		g.add(box('Body', 0), head);
		const clip = new THREE.AnimationClip('Idle', 2, [
			new THREE.NumberKeyframeTrack('Body.position[y]', [0, 2], [0.5, 0.6])
		]);
		const r = inspectGlb(THREE, { scene: g, animations: [clip] });
		expect(formatBrief(r).split('\n')).toEqual([
			'Passed. Size: 1.00 × 2.00 × 1.00 m (x × y × z). Feet at y = 0.00; centre offset x 0.00, z 0.00.',
			'2 meshes, 24 triangles, 2 draw calls. Watertight: all 2 meshes (no boundary or non-manifold edges).',
			'Clips (no problems found): Idle 2.00 s.'
		]);
	});

	it('keeps what is worth a look: floating parts and warnings', () => {
		const g = new THREE.Group();
		g.add(box('Body', 0), box('Hat', 5));
		const text = formatBrief(inspectGlb(THREE, { scene: g, animations: [] }), {
			clipDetail: ['Clip Idle: 2.00 s, 1 tracks.']
		});
		expect(text).toContain('Floating (touch nothing): Body, Hat.');
		expect(text).not.toContain('Materials:');
		expect(text.endsWith('Clip Idle: 2.00 s, 1 tracks.')).toBe(true);
	});
});
