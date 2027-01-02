/** Judging a finished GLB, as a 3D server makes and rigs it, in place of a build module. */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import * as THREE from 'three';
import { GLTFExporter } from 'three/examples/jsm/exporters/GLTFExporter.js';

const runner = vi.hoisted(() => ({ runBuildModule: vi.fn() }));
vi.mock('3d_model_checker_core/three/runModule', () => runner);

import { box, clip, fingeredFigure, move, turn } from '3d_model_checker_core/glb/motionFixtures';
import { disposeTree, loadGlb } from '3d_model_checker_core/glb/load';
import { judgeModel, type ModelStage } from './verdict';
import { modelFiles } from '#lib/models3d/spec/paths.ts';
import type { ModelEntry } from '#lib/models3d/spec/types.ts';

const ogre: ModelEntry = {
	id: 'ogre',
	title: 'Ogre',
	description: 'a fat ogre',
	height_m: 2.3,
	parts: [],
	clips: [{ name: 'Wave', seconds: 1, loop: true, action: 'waves' }],
	dir: 'assets/generated/model/ogre/'
};
const paths = modelFiles(ogre);
const MADE = `${ogre.dir}ogre.made.glb`;

const files = new Map<string, Uint8Array>();
const io = {
	read: async (path: string) => {
		const f = files.get(path);
		if (f === undefined) throw 'No such file';
		return [...f];
	},
	cwd: '/proj',
	runFrame: async () => {}
};

async function save(scene: THREE.Object3D, path = MADE) {
	const out = await new GLTFExporter().parseAsync(scene, { binary: true });
	files.set(`/proj/${path}`, new Uint8Array(out as ArrayBuffer));
}

/** A server's model: one mesh with no name, 1 m tall, its middle at the origin. */
function lump(): THREE.Group {
	const root = new THREE.Group();
	root.add(box('', [0.5, 1, 0.5]));
	return root;
}

const judge = (stage: ModelStage, entry = ogre, glb = MADE) =>
	judgeModel({ entry, files: paths, stage, source: { glb }, io });

async function sceneOf(glb: Uint8Array | null) {
	const loaded = await loadGlb(glb!);
	if ('error' in loaded) throw new Error(loaded.error);
	const { scene } = loaded.gltf;
	const { min, max } = new THREE.Box3().setFromObject(scene);
	const names: string[] = [];
	scene.traverse((o) => names.push(o.name));
	disposeTree(scene);
	return { min, max, names };
}

/** What the animation module gives: `clips` as the frame sends them. */
const animates = (clips: THREE.AnimationClip[], missingTracks: string[] = []) =>
	runner.runBuildModule.mockResolvedValue({
		glb: null,
		clips: clips.map((c) => THREE.AnimationClip.toJSON(c)),
		errors: [],
		missingTracks
	});

const wave = () => clip('Wave', 1, turn('LeftUpperArm', [0, 0, 1], [0, 0.5, 1], [0, 40, 0]));

beforeEach(() => {
	// jsdom has no WebGL: the sheets can't draw, and say so.
	vi.spyOn(console, 'warn').mockImplementation(() => {});
	files.clear();
	files.set(`/proj/${paths.anim}`, new TextEncoder().encode('export default () => [];'));
	runner.runBuildModule.mockReset();
});

describe('judging a finished GLB', () => {
	it('sets its height, its place and its names, and runs no build module', async () => {
		await save(lump());
		const v = await judge('create');
		expect(v.problems).toEqual([]);
		expect(v.done).toBe(true);
		expect(v.text.split('\n')[0]).toBe(`Checked ${MADE}.`);
		expect(runner.runBuildModule).not.toHaveBeenCalled();
		// Nothing bends without a skeleton.
		expect(v).toMatchObject({ bend: null, bendPng: null });
		const { min, max, names } = await sceneOf(v.glb);
		expect(min.y).toBeCloseTo(0);
		expect(max.y).toBeCloseTo(2.3);
		expect(names).toContain('ogre');
	});

	it('leaves one that fits already as it is', async () => {
		await save(lump());
		const first = await judge('create');
		files.set(`/proj/${MADE}`, first.glb!);
		const again = await judge('create');
		const count = async (glb: Uint8Array | null) => (await sceneOf(glb)).names.length;
		expect(await count(again.glb)).toBe(await count(first.glb));
	});

	it('bends a rigged one, and gives its bones and how each pose went', async () => {
		await save(fingeredFigure(4).root);
		const v = await judge('create');
		expect(v.done).toBe(true);
		expect(v.bend?.skeleton).toBe('humanoid');
		expect(v.bend?.boneNames).toContain('LeftUpperArm');
		expect(v.bend?.poses.length).toBeGreaterThan(3);
		expect(v.bend?.poses.every((p) => p.stretched === 0)).toBe(true);
		expect(v.text).toContain('Bend test: a human-like skeleton of 14 bones');
		expect(v.text).not.toContain('pass bend: true');
	});

	it('says when the file cannot be read, or is no GLB', async () => {
		const gone = await judge('create');
		expect(gone).toMatchObject({ done: false, glb: null });
		expect(gone.problems).toEqual([`Could not read ${MADE}: No such file`]);

		files.set(`/proj/${MADE}`, new TextEncoder().encode('not a model'));
		const bad = await judge('create');
		expect(bad).toMatchObject({ done: false, glb: null });
		expect(bad.text).toContain(`Fix ${MADE}`);
	});

	describe('animated', () => {
		const rigged = { ...ogre, height_m: 0.92 };

		it('adds the clips to the file, at the size it has', async () => {
			await save(fingeredFigure(4).root);
			const before = await sceneOf(files.get(`/proj/${MADE}`)!);
			animates([wave()]);
			const v = await judge('animate', rigged);
			expect(v.problems).toEqual([]);
			expect(v.done).toBe(true);
			expect(v.text.split('\n')[0]).toBe(`Wrote ${paths.glb}.`);
			expect(v.bend).toBeNull();
			const loaded = await loadGlb(v.glb!);
			if ('error' in loaded) throw new Error(loaded.error);
			expect(loaded.gltf.animations.map((a) => a.name)).toEqual(['Wave']);
			expect((await sceneOf(v.glb)).min.y).toBeCloseTo(before.min.y);
		});

		it('fails a missing clip, and tracks for bones it does not have', async () => {
			await save(fingeredFigure(4).root);
			animates(
				[
					clip(
						'Nod',
						1,
						turn('Chest', [1, 0, 0], [0, 0.5, 1], [0, 10, 0]),
						move(
							'Tail',
							[0, 1],
							[
								[0, 0, 0],
								[0, 0, 0]
							]
						)
					)
				],
				['Tail.position']
			);
			const v = await judge('animate', rigged);
			expect(v.done).toBe(false);
			expect(v.problems).toContain('Missing clip "Wave".');
			expect(v.problems).toContain("Tracks name nodes the model doesn't have: Tail.position.");
		});

		it('gives no GLB when the module fails, makes nothing, or moves what a file cannot hold', async () => {
			await save(fingeredFigure(4).root);
			runner.runBuildModule.mockResolvedValue({
				glb: null,
				errors: [{ kind: 'error', message: 'boom', line: 3, file: 'anim' }],
				missingTracks: []
			});
			const threw = await judge('animate', rigged);
			expect(threw).toMatchObject({ done: false, glb: null });
			expect(threw.problems).toEqual([`${paths.anim}:3: boom`]);

			animates([]);
			const none = await judge('animate', rigged);
			expect(none.problems).toEqual([`${paths.anim}: animate() returned no clips.`]);

			const fade = new THREE.NumberKeyframeTrack('Figure.material.opacity', [0, 1], [1, 0]);
			animates([new THREE.AnimationClip('Wave', 1, [fade])]);
			const unheld = await judge('animate', rigged);
			expect(unheld.glb).toBeNull();
			expect(unheld.problems[0]).toContain('not Figure.material.opacity.');
		});
	});
});
