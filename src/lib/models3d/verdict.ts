/**
 * Whether one model in a models.json run is done, decided in code: build it
 * as `check_3d` would (same loader, same check), then hold it against its
 * spec entry: its height, its named parts and, once animated, its clips. The
 * job gates on `done`; the agent gets `text` and the sheets, which are what
 * `check_3d` would have shown it. Writes nothing; the pipeline writes.
 *
 * A model made by a 3D server is a GLB already (`ModelSource`). It is sized,
 * stood on the floor and named here instead of built, its clips are added to
 * the file, and a rigged one goes through the bend test.
 */
import { addClips } from '3d_model_checker_core/glb/addClips';
import type { BendReport } from '3d_model_checker_core/glb/bend';
import { checkGlb, type GlbCheck } from '3d_model_checker_core/glb/check';
import { HEIGHT_TOLERANCE, inspectGlb } from '3d_model_checker_core/glb/report';
import { disposeTree, loadGlb } from '3d_model_checker_core/glb/load';
import { inspectMotion, type ClipFlags, type ClipMotion } from '3d_model_checker_core/glb/motion';
import { clipNotes, clipProblems } from '3d_model_checker_core/glb/motionFormat';
import { bonesOf } from '3d_model_checker_core/glb/rig';
import {
	errorLines,
	failed,
	loadAnimRun,
	loadModuleRun,
	clampedLine,
	missingLine,
	readFile,
	runFailure,
	SHEET_NOTE,
	type LoadIo,
	type ModulePaths
} from '3d_model_checker_core/three/load';
import type { NormaliseOptions } from '3d_model_checker_core/glb/normalise';
import type { ModelFiles } from '#lib/models3d/spec/paths.ts';
import type { ModelEntry } from '#lib/models3d/spec/types.ts';

export type ModelStage = 'create' | 'animate';

/** A finished model to judge in place of the entry's build module. */
export interface ModelSource {
	/** The GLB, relative to the working folder. */
	glb: string;
}

export interface ModelVerdict {
	done: boolean;
	/** What keeps it from done, one sentence each. */
	problems: string[];
	/** What the check reported that doesn't block. */
	warnings: string[];
	/** What `check_3d` would say for the same files. */
	text: string;
	/** The still render sheet, or null when it couldn't be drawn or nothing built. */
	sheetPng: string | null;
	/** A motion sheet per spec clip the GLB has, keyed by clip name (animate stage only). */
	clipSheets: Record<string, string>;
	/** How a rigged GLB took the bend test (create stage only); it reports, and blocks nothing. */
	bend: BendReport | null;
	/** The rig in each pose of that test, or null when it couldn't be drawn or wasn't run. */
	bendPng: string | null;
	/** The GLB to write, or null when nothing passed the check. */
	glb: Uint8Array | null;
}

export interface JudgeInput {
	entry: ModelEntry;
	files: ModelFiles;
	stage: ModelStage;
	/** What to judge; the entry's build module when left out. */
	source?: ModelSource;
	io: LoadIo;
	signal?: AbortSignal;
}

const metres = (m: number) => `${Number(m.toFixed(2))} m`;

function notDone(problems: string[], text: string): ModelVerdict {
	return {
		done: false,
		problems,
		warnings: [],
		text,
		sheetPng: null,
		clipSheets: {},
		bend: null,
		bendPng: null,
		glb: null
	};
}

/** A GLB ready to check, or the verdict when there is none. */
type Loaded =
	| {
			glb: Uint8Array;
			/** The text's first lines: what was written or checked, and what the run dropped. */
			lines: string[];
			/** Tracks naming a node the model doesn't have. */
			missing: string[];
			/** What to fix when the check fails. */
			path: string;
	  }
	| { verdict: ModelVerdict };

const problemText = (line: string) => line.replace(/^- /, '');

/** Run the entry's modules. */
async function fromModule({ files, stage, io, signal }: JudgeInput): Promise<Loaded> {
	const paths: ModulePaths = {
		build: files.build,
		anim: stage === 'animate' ? files.anim : undefined
	};
	const run = await loadModuleRun(paths, io, signal);
	if ('refused' in run) return { verdict: notDone([run.refused], run.refused) };
	if (run.errors.length || !run.glb) {
		const lines = errorLines(run.errors, paths.anim).map(problemText);
		return {
			verdict: notDone(
				lines.length ? lines : ['build() exported nothing.'],
				runFailure(run.errors, paths)
			)
		};
	}
	return {
		glb: run.glb,
		lines: [`Wrote ${files.glb}.`, ...missingLine(run.missing), ...clampedLine(run.clamped)],
		missing: run.missing,
		path: files.build
	};
}

/** Read a finished GLB and, at the animate stage, add the clips its animation module makes. */
async function fromGlb(input: JudgeInput, path: string): Promise<Loaded> {
	const { files, stage, io, signal } = input;
	const got = await readFile(path, io);
	if ('refused' in got) return { verdict: notDone([got.refused], got.refused) };
	const glb = new Uint8Array(got.bytes);
	if (stage === 'create') return { glb, lines: [`Checked ${path}.`], missing: [], path };

	const { anim } = files;
	const fail = (problem: string, fix: string): Loaded => ({
		verdict: notDone([problem], failed([`- ${problem}`], fix))
	});
	const run = await loadAnimRun(glb, anim, io, signal);
	if ('refused' in run) return { verdict: notDone([run.refused], run.refused) };
	if (run.errors.length) {
		return {
			verdict: notDone(
				errorLines(run.errors, anim).map(problemText),
				runFailure(run.errors, { build: path, anim })
			)
		};
	}
	if (!run.clips.length) return fail(`${anim}: animate() returned no clips.`, anim);
	const added = await addClips(glb, run.clips);
	if ('error' in added) return fail(added.error, path);
	// A track with no node is in `missing`; the rest are kinds a file can't hold.
	const unheld = added.dropped.filter((t) => !run.missing.includes(t));
	if (unheld.length) {
		return fail(
			`${anim}: only position, quaternion and scale tracks can go into a .glb, not ${unheld.slice(0, 12).join(', ')}.`,
			anim
		);
	}
	return {
		glb: added.bytes,
		lines: [`Wrote ${files.glb}.`, ...missingLine(run.missing)],
		missing: run.missing,
		path
	};
}

/** How far off a made model's size and place may be before it is set again, as a share of its height. */
const PLACE_TOLERANCE = 0.01;

/**
 * What a made GLB still needs to match its entry. Setting its size puts the
 * scene under one more node, so one that fits already (a rig of a model that
 * was set before) is left alone.
 */
async function toSet(glb: Uint8Array, entry: ModelEntry): Promise<NormaliseOptions> {
	const loaded = await loadGlb(glb);
	// The check says why it can't be read.
	if ('error' in loaded) return {};
	const { min, max, size } = inspectGlb(loaded.THREE, loaded.gltf).bounds;
	disposeTree(loaded.gltf.scene);
	const off = PLACE_TOLERANCE * entry.height_m;
	const fits =
		Math.abs(size[1] - entry.height_m) <= off &&
		Math.abs(min[1]) <= off &&
		Math.abs(min[0] + max[0]) / 2 <= off &&
		Math.abs(min[2] + max[2]) / 2 <= off;
	return { name: entry.id, ...(fits ? {} : { height: entry.height_m, ground: true }) };
}

/** The check of a rigged GLB with its bend test, or null when it can't be bent. */
async function bendGlb(glb: Uint8Array): Promise<GlbCheck | null> {
	const bent = await checkGlb(glb, { bend: true });
	return 'problems' in bent ? null : bent;
}

/** The motion sheet of each spec clip the GLB has, by clip name. */
async function drawClips(
	glb: Uint8Array,
	entry: ModelEntry,
	has: ClipMotion[],
	flags: Record<string, ClipFlags>
): Promise<Record<string, string>> {
	const sheets: Record<string, string> = {};
	for (const c of entry.clips) {
		if (!has.some((m) => m.name === c.name)) continue;
		const shown = await checkGlb(glb, { clip: c.name, clips: flags });
		if (!('problems' in shown) && shown.png !== null) sheets[c.name] = shown.png;
	}
	return sheets;
}

/** Build or read one model, check it and compare it with its spec entry. */
export async function judgeModel(input: JudgeInput): Promise<ModelVerdict> {
	const { entry, stage, source } = input;
	const run = source ? await fromGlb(input, source.glb) : await fromModule(input);
	if ('verdict' in run) return run.verdict;
	const made = source !== undefined && stage === 'create';

	// The spec says what each clip is; the agent's own check_3d flags don't count here.
	const flags = Object.fromEntries(
		entry.clips.map((c) => [c.name, { loop: c.loop, airborne: c.airborne }])
	);
	const set = made ? await toSet(run.glb, entry) : {};
	const checked = await checkGlb(run.glb, { ...set, clips: flags });
	if ('problems' in checked) {
		return notDone(
			checked.problems,
			failed(
				checked.problems.map((p) => `- ${p}`),
				run.path
			)
		);
	}
	const problems = [...checked.report.problems];
	const h = checked.report.height;
	if (Math.abs(h - entry.height_m) > HEIGHT_TOLERANCE * entry.height_m) {
		problems.push(
			`Height is ${metres(h)}; the spec says ${metres(entry.height_m)} (±${HEIGHT_TOLERANCE * 100}%).`
		);
	}

	const seen = await inspectNodes(checked.bytes, entry.parts, flags);
	problems.push(...seen.problems);
	problems.push(...checked.invalid.map((l) => `glTF validation: ${problemText(l)}`));
	let clipSheets: Record<string, string> = {};
	if (stage === 'animate') {
		problems.push(...clipVerdict(entry, seen.clips, run.missing));
		clipSheets = await drawClips(checked.bytes, entry, seen.clips, flags);
	}

	const bent = made && seen.skinned ? await bendGlb(checked.bytes) : null;

	const text = [
		...run.lines,
		bent?.text ?? checked.text,
		// check_3d adds the note when it attaches the sheet for a model that can see.
		...(checked.png !== null ? [SHEET_NOTE] : [])
	].join('\n');
	return {
		done: problems.length === 0,
		problems,
		warnings: [
			...checked.report.warnings,
			...(stage === 'animate'
				? seen.clips.flatMap((m) => clipNotes(m).map((n) => `Clip "${m.name}": ${n}.`))
				: [])
		],
		text,
		sheetPng: checked.png,
		clipSheets,
		bend: bent?.bend ?? null,
		bendPng: bent?.png ?? null,
		glb: checked.bytes
	};
}

/**
 * The spec's parts the GLB has no node for, and its clips' motion. Pivots are
 * groups, not meshes, so the report's part list can't answer this: look in
 * the scene. The loader writes a name with spaces or dots in a binding-safe
 * form, so that spelling counts too.
 */
async function inspectNodes(
	glb: Uint8Array,
	parts: string[],
	flags: Record<string, ClipFlags>
): Promise<{ problems: string[]; clips: ClipMotion[]; skinned: boolean }> {
	const loaded = await loadGlb(glb);
	if ('error' in loaded) return { problems: [loaded.error], clips: [], skinned: false };
	const { THREE, gltf } = loaded;
	const has = (name: string) =>
		gltf.scene.getObjectByName(name) !== undefined ||
		gltf.scene.getObjectByName(THREE.PropertyBinding.sanitizeNodeName(name)) !== undefined;
	const problems = parts
		.filter((p) => !has(p))
		.map((p) => `Missing part "${p}": name the pivot exactly so.`);
	const clips = inspectMotion(THREE, gltf, { clips: flags });
	const skinned = bonesOf(gltf.scene) !== null;
	disposeTree(gltf.scene);
	return { problems, clips, skinned };
}

/** What keeps the clips from done: missing ones, dropped tracks, motion faults (open loops among them). */
function clipVerdict(entry: ModelEntry, clips: ClipMotion[], missing: string[]): string[] {
	const out: string[] = [];
	for (const c of entry.clips) {
		if (!clips.some((m) => m.name === c.name)) out.push(`Missing clip "${c.name}".`);
	}
	if (missing.length) {
		out.push(`Tracks name nodes the model doesn't have: ${missing.slice(0, 12).join(', ')}.`);
	}
	for (const m of clips) {
		for (const p of clipProblems(m)) out.push(`Clip "${m.name}": ${p}.`);
	}
	return out;
}
