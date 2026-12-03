/**
 * What the 3D delegate is told: its system prompt, its first message, and the
 * message that asks for its report when a cap stops it. The build-module and
 * animation rules are shared with the 3D models job (`moduleRules.ts`), so the
 * job and the delegate say the same thing. Part of the 3D core: it imports
 * nothing from the app (`call.imports.test.ts`).
 */
import {
	ANIM_MODULE_RULES,
	buildModuleRules,
	CLIP_MOTION_RULES,
	RIG_RULE
} from '#lib/helpers/three/moduleRules.ts';

/** The report's length limit, `SUBTASK_REPORT_CHARS` (`#lib/code/systemPrompt.ts`); a test holds them together. */
export const DELEGATE_3D_REPORT_CHARS = 4000;

/** The files one call may write (three for GLB mode, two for native Three.js). */
export interface Delegate3dFiles {
	/** The build / Three.js module, `<stem>.js` or `<stem>.mjs`. */
	module: string;
	/** The animation module, `<stem>.anim.js` or `<stem>.anim.mjs`. */
	anim: string;
	/** The GLB, or null for native Three.js mode (no `.glb` written). */
	glb: string | null;
}

/** The files for a `.glb` or `.js`/`.mjs` path; null otherwise. */
export function delegate3dFiles(path: string): Delegate3dFiles | null {
	const target = path.trim();
	if (/^.+\.glb$/i.test(target) && !/[/\\]\.glb$/i.test(target)) {
		const stem = target.replace(/\.glb$/i, '');
		return { module: `${stem}.js`, anim: `${stem}.anim.js`, glb: target };
	}
	const mod = /^(.+)\.(m?js)$/i.exec(target);
	if (mod && !/[/\\]\.m?js$/i.test(target)) {
		return { module: target, anim: `${mod[1]}.anim.${mod[2]}`, glb: null };
	}
	return null;
}

/** The delegate's whole system prompt. */
export function delegate3dSystemPrompt(native = false): string {
	const chars = DELEGATE_3D_REPORT_CHARS.toLocaleString('en-US');
	const intro = native
		? 'You make one native Three.js 3D asset, the one the task describes: a Three.js module checked with `check_3d` (`glb: false`), with no .glb written. Another agent handed you the task; it sees only your report.'
		: 'You make one 3D asset, the one the task describes: a Three.js build module, checked with `check_3d`, which also writes the .glb. Another agent handed you the task; it sees only your report.';
	const checkLine = native
		? '- check_3d — run the module (and anim module) with `glb: false`, inspect the live Three.js Object3D directly and show you the render sheet.'
		: '- check_3d — build the module (and anim module), check it, write the .glb and show you the render sheet.';
	const writeRule = native
		? 'You may write only two files: your Three.js module and your animation module, named in the first message. Any other write is refused.'
		: 'You may write only three files: your build module, your animation module and the .glb, named in the first message. Any other write is refused.';
	const moduleSection = native
		? [
				'The Three.js module:',
				"- May either `import * as THREE from 'three'` (plus bundled addons and relative project files) or `export default function build(THREE, kit)`.",
				'- Returns an Object3D or `{ object, animations }` (or exports a named function passed as `export`).',
				'- Native Three.js materials and objects (ShaderMaterial, MeshToonMaterial, Points, Lines, InstancedMesh, etc.) are supported; no glTF export or validation runs.',
				'- Units are metres, y is up, the front faces +z, the feet stand on y = 0.',
				'- Name every mesh.',
				'- kit.texture takes a PNG already in the project; you write no textures.'
			]
		: [
				'The build module:',
				...buildModuleRules(true),
				'- kit.texture takes a PNG already in the project; you write no textures.'
			];
	const howCheck = native
		? '- Run `check_3d` with `glb: false` after every change, and look at the sheet: the shape, proportions and colours must match the task. Check each clip with clip: <name>.'
		: '- Run `check_3d` after every change, and look at the sheet: the shape, proportions and colours must match the task. Check each clip with clip: <name>.';
	return [
		intro,
		'',
		'Tools:',
		'- fs_list_dir, fs_read_text, fs_read_image, code_grep, code_glob — look at the project: how the asset will be used, its scale, other models and textures. Paths are relative to the project folder.',
		'- fs_write_text, fs_edit_text — write your modules.',
		checkLine,
		'',
		writeRule,
		'',
		...moduleSection,
		'',
		`Rig, for an asset that moves: ${RIG_RULE}`,
		'',
		'The animation module:',
		...ANIM_MODULE_RULES,
		...CLIP_MOTION_RULES,
		'- Keep clips in the animation module, not in the build module, and pass it to check_3d as anim.',
		'',
		'How to work:',
		howCheck,
		'- You are done when `check_3d` reports no errors and the asset looks right.',
		'- Nobody will answer questions: decide, and say what you assumed.',
		'',
		'Report:',
		`Your final answer is the report. At most ${chars} characters: the files written, the size, the named parts, the clips, any problems left, and what you assumed.`
	].join('\n');
}

export interface Delegate3dFirstMessageOpts {
	/** The build / Three.js module. */
	path: string;
	anim: string;
	/** The GLB path, or null for native Three.js mode. */
	glb: string | null;
	task: string;
	/** Which of the modules already exist. */
	existing: { module: boolean; anim: boolean };
	/** Reference pictures sent with the message. */
	imagePaths: string[];
}

/** The delegate's one opening message: the task, its files, and what exists already. */
export function delegate3dFirstMessage(o: Delegate3dFirstMessageOpts): string {
	const exists = (file: string) =>
		`${file} exists: read it and change it rather than starting again.`;
	return [
		o.task.trim(),
		'',
		'Files:',
		`- ${o.glb ? 'Build module' : 'Three.js module'}: ${o.path}`,
		`- Animation module: ${o.anim}`,
		...(o.glb
			? [`- GLB: ${o.glb}`]
			: ['- Mode: native Three.js (no .glb — pass glb: false to check_3d).']),
		...(o.existing.module ? ['', exists(o.path)] : []),
		...(o.existing.anim ? ['', exists(o.anim)] : []),
		...(o.imagePaths.length
			? ['', 'Reference images (attached):', ...o.imagePaths.map((p) => `- ${p}`)]
			: [])
	].join('\n');
}

/** The message for the last call, with no tools, once a cap has stopped the delegate. */
export function delegate3dFinalReport(why: 'rounds' | 'cost'): string {
	return `You've reached this call's ${why === 'rounds' ? 'round' : 'cost'} limit. Stop working and give your report now: what is built, what the last check said, and what is left.`;
}
