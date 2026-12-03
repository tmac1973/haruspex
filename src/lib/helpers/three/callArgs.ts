/**
 * `check_3d`'s schema, description and argument parser. Split out of `call.ts`
 * to keep both modules concise and under the line-count limit.
 */
import type { CheckOptions } from '#lib/glb/check.ts';
import type { ClipFlags } from '#lib/glb/motion.ts';
import {
	defaultGlbPath,
	MODEL_FILE as MODEL,
	MODULE_FILE as MODULE
} from '#lib/helpers/three/output.ts';

export const CHECK_3D_DESCRIPTION = `Build a 3D model from a Three.js module you write, inspect a native Three.js module directly without writing a .glb (glb: false), or check a .glb made another way (Blender). Returns size, parts and problems, and a render sheet (front, right, back, left, top, three-quarter, over a floor grid whose spacing is labelled). View names are where the camera stands as you face the model's front: "right" looks from +x and so shows the model's own left side.
A module may either export \`default function build(THREE, kit)\` (no imports needed) or be a normal ES module using \`import * as THREE from 'three'\`, bundled three addons (RoundedBoxGeometry, ConvexGeometry, ParametricGeometry, BufferGeometryUtils), and relative project imports (\`./...\`). It returns an Object3D, \`{ object, animations }\`, or \`{ scene, animations }\` (or exports an Object3D directly); pass \`export\` for a named export other than \`default\` or \`build\`:
\`\`\`js
export default function build(THREE, kit) {
  const asset = new THREE.Group();
  const glass = new THREE.MeshStandardMaterial({ color: 0x4aa8e0, transparent: true, opacity: 0.5 });
  const pts = [[0, 0], [0.12, 0.02], [0.15, 0.1], [0.05, 0.22], [0.04, 0.3]].map(([x, y]) => new THREE.Vector2(x, y));
  const flask = new THREE.Mesh(new THREE.LatheGeometry(pts, 10), glass);
  flask.name = 'Flask';
  asset.add(flask);
  return asset;
}
\`\`\`
For a Three.js game where you do not want a .glb, pass \`glb: false\`: the live Three.js Object3D is inspected and rendered directly (no GLTFExporter, no glTF validation, no .glb written — supports ShaderMaterial, MeshToonMaterial, Points, Lines, InstancedMesh, etc.).
Animate with tracks on named nodes, e.g. new THREE.QuaternionKeyframeTrack('Shin_L.quaternion', [0, 0.5], [...]); every call checks each clip, and clip: "Walk" shows it moving. A walk or run plays in place: the body stays over the origin and planted feet move back (-z) at one steady speed. A loop ends on its first pose at the same speed; a one-shot starts and ends at rest. Names decide which clips loop (Idle, Walk, Run, Fly, Hover, Swim) and which may leave the floor (runs, jumps, flight); pass clips to say otherwise. Clips may live in their own module, passed as anim: its default export animate(THREE, object, kit) gets the built object and returns an array of AnimationClip. kit.texture('textures/bark.png') gives a Texture from a PNG next to the module; pass the path as a string literal. To change an existing clip, call check_3d with clip on it first, before editing, and after each change; look at poses this way, not with scripts of your own.
Name every mesh and material. Units are metres, y is up, the front faces +z.`;

/** The JSON schema of `check_3d`'s arguments. */
export const CHECK_3D_PARAMETERS = {
	type: 'object',
	properties: {
		path: {
			type: 'string',
			description: 'A .js/.mjs build module, or a .glb/.gltf file, relative to the session folder.'
		},
		anim: {
			type: 'string',
			description:
				'An animation module (.js): its default export animate(THREE, object, kit) returns an array of AnimationClip for the object path builds. Only with a module path.'
		},
		out: {
			type: 'string',
			description:
				'Where to write the GLB. A module defaults to its own name with .glb; a .glb needs out to be normalised.'
		},
		glb: {
			type: 'boolean',
			description:
				'Export and write a .glb (default true for modules). Set false to inspect a native Three.js module directly without writing a .glb or running glTF validation.'
		},
		export: {
			type: 'string',
			description:
				'Name of a function or Object3D exported by the module (when not using default or build). Only with a module path.'
		},
		height: {
			type: 'number',
			description: 'Scale the model uniformly to this many metres tall.'
		},
		ground: {
			type: 'boolean',
			description: 'Put the feet on y = 0, centred on x and z.'
		},
		max_triangles: {
			type: 'number',
			description: 'Warn when the model has more triangles than this.'
		},
		clip: {
			type: 'string',
			description: "An animation clip's name: show that clip moving instead of the still sheet."
		},
		view: {
			type: 'string',
			description:
				'A part to see close up instead of the whole: a mesh or pivot name, or "head". The same six views, framed on it.'
		},
		clips: {
			type: 'object',
			description:
				'Per clip, what it is when its name says otherwise: { "Hover": { "loop": true, "airborne": true } }. loop: it cycles, so it must end on its first pose. airborne: it leaves the floor on purpose. A flag you leave out goes by the name. The clip line says what you set.',
			additionalProperties: {
				type: 'object',
				properties: { loop: { type: 'boolean' }, airborne: { type: 'boolean' } }
			}
		},
		spec_height: {
			type: 'number',
			description: 'The height the model should be, in metres: warns when it is off by over 10%.'
		}
	},
	required: ['path']
};

export interface ParsedCheck3dArgs {
	path: string;
	/** An animation module run beside the build module `path`. */
	anim?: string;
	out?: string;
	/** Native Three.js mode (`glb: false`): inspect live Object3D, write no GLB. */
	native: boolean;
	/** Named export to invoke/inspect instead of `default` / `build`. */
	exportName?: string;
	opts: CheckOptions;
}

function numberProblem(height: unknown, max: unknown): string | null {
	if (
		height !== undefined &&
		!(typeof height === 'number' && Number.isFinite(height) && height > 0)
	) {
		return 'height must be a number of metres above 0.';
	}
	if (max !== undefined && !(typeof max === 'number' && Number.isInteger(max) && max > 0)) {
		return 'max_triangles must be a whole number above 0.';
	}
	return null;
}

function outPath(
	raw: unknown,
	path: string,
	normalise: boolean
): { out: string | undefined } | string {
	const out = typeof raw === 'string' && raw.trim() ? raw.trim() : undefined;
	if (out !== undefined && !/\.glb$/i.test(out)) return 'out must end in .glb.';
	if (out !== undefined && out === path) return 'out must not be the file you are checking.';
	if (MODULE.test(path)) return { out: out ?? defaultGlbPath(path) };
	if (normalise && out === undefined) {
		return 'Pass out: normalising a .glb writes a copy there and leaves the original alone.';
	}
	return { out };
}

function animPath(raw: unknown, path: string): string | undefined | { problem: string } {
	const anim = typeof raw === 'string' && raw.trim() ? raw.trim() : undefined;
	if (anim === undefined) return undefined;
	if (!MODULE.test(path)) {
		return { problem: 'anim works only with a .js or .mjs build module as path.' };
	}
	if (!MODULE.test(anim)) return { problem: 'anim must be a .js or .mjs module.' };
	if (anim === path) return { problem: 'anim must be a different file from path.' };
	return anim;
}

function showProblem(clip: unknown, view: unknown, spec: unknown): string | null {
	if (spec !== undefined && !(typeof spec === 'number' && Number.isFinite(spec) && spec > 0)) {
		return 'spec_height must be a number of metres above 0.';
	}
	if (clip !== undefined && !(typeof clip === 'string' && clip.trim())) {
		return 'clip must be the name of an animation clip.';
	}
	if (view !== undefined && !(typeof view === 'string' && view.trim())) {
		return 'view must be a part\'s name, or "head".';
	}
	if (view !== undefined && clip !== undefined) return 'Pass view or clip, not both.';
	return null;
}

function clipFlagsArg(raw: unknown): Record<string, ClipFlags> | undefined | string {
	if (raw === undefined) return undefined;
	const bad =
		'clips must map clip names to { loop, airborne }, e.g. { "Hover": { "loop": true, "airborne": true } }.';
	const isObject = (v: unknown): v is Record<string, unknown> =>
		!!v && typeof v === 'object' && !Array.isArray(v);
	const isFlag = (v: unknown) => v === undefined || typeof v === 'boolean';
	if (!isObject(raw)) return bad;
	const out: Record<string, ClipFlags> = {};
	for (const [name, v] of Object.entries(raw)) {
		if (!isObject(v)) return bad;
		const { loop, airborne, ...rest } = v;
		if (Object.keys(rest).length || !isFlag(loop) || !isFlag(airborne)) return bad;
		out[name] = { loop: loop as boolean | undefined, airborne: airborne as boolean | undefined };
	}
	return out;
}

function nativeArgs(
	args: Record<string, unknown>,
	path: string
): { native: boolean; exportName?: string } | string {
	if (args.glb !== undefined && typeof args.glb !== 'boolean') {
		return 'glb must be true or false.';
	}
	const native = args.glb === false;
	if (native && !MODULE.test(path)) return 'glb: false works only with a .js or .mjs module.';
	if (native && args.out !== undefined) return 'Pass either out or glb: false, not both.';
	if (native && (args.height !== undefined || args.ground === true)) {
		return 'height and ground only apply when writing a .glb; with glb: false, scale or ground the object in your module.';
	}
	if (args.export === undefined) return { native };
	if (!MODULE.test(path)) return 'export works only with a .js or .mjs module.';
	const exportName = typeof args.export === 'string' ? args.export.trim() : '';
	if (!exportName) return 'export must be the name of an exported function or Object3D.';
	return { native, exportName };
}

/** The arguments, checked, or why they can't be used. */
export function parseCheck3dArgs(args: Record<string, unknown>): ParsedCheck3dArgs | string {
	const path = typeof args.path === 'string' ? args.path.trim() : '';
	if (!MODULE.test(path) && !MODEL.test(path)) {
		return 'path must be a .js or .mjs build module, or a .glb or .gltf file.';
	}
	const nat = nativeArgs(args, path);
	if (typeof nat === 'string') return nat;
	const anim = animPath(args.anim, path);
	if (typeof anim === 'object') return anim.problem;
	const { height, ground, max_triangles: max, clip, view, spec_height: spec } = args;
	const bad = numberProblem(height, max) ?? showProblem(clip, view, spec);
	if (bad) return bad;
	const flags = clipFlagsArg(args.clips);
	if (typeof flags === 'string') return flags;
	const out = nat.native
		? { out: undefined }
		: outPath(args.out, path, height !== undefined || ground === true);
	if (typeof out === 'string') return out;
	return {
		path,
		anim,
		out: out.out,
		native: nat.native,
		exportName: nat.exportName,
		opts: {
			height: height as number | undefined,
			ground: ground === true,
			maxTriangles: max as number | undefined,
			clip: typeof clip === 'string' ? clip.trim() : undefined,
			view: typeof view === 'string' ? view.trim() : undefined,
			specHeight: spec as number | undefined,
			clips: flags
		}
	};
}
