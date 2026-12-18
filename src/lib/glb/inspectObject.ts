/**
 * Inspect and render a live Three.js Object3D + clips without going through
 * GLB bytes or glTF validation. Shared by `checkGlb` (`check.ts`) and native
 * Three.js mode inside the sandboxed kit (`helpers/three/kitEntry.ts`).
 */
import type { AnimationClip } from 'three';
import { formatBrief, formatReport } from '#lib/glb/format.ts';
import { disposeTree, type LoadedGlb, type Three } from '#lib/glb/load.ts';
import { inspectMotion, type MotionOptions } from '#lib/glb/motion.ts';
import { clipNotes, clipProblems, formatClip, formatClipLines } from '#lib/glb/motionFormat.ts';
import { renderMotionSheet } from '#lib/glb/motionSheet.ts';
import { inspectGlb, type Bounds, type GlbReport } from '#lib/glb/report.ts';
import { closeUpBounds, renderSheet } from '#lib/glb/sheet.ts';

export interface ObjectCheckOptions extends MotionOptions {
	maxTriangles?: number;
	/** A clip to show moving: its motion sheet replaces the still sheet. */
	clip?: string;
	/** A part (a node's name, or "head") to show close up in place of the whole. */
	view?: string;
	/** The height it should be (m): the report warns when it is off by over 10%. */
	specHeight?: number;
	/** Native Three.js object (not a GLB): allow non-mesh renderables, skip engine-only warnings. */
	native?: boolean;
}

export interface ObjectCheck {
	report: GlbReport;
	text: string;
	/**
	 * The report in brief, for a clean pass (`formatBrief`): set when no clip
	 * has a problem. A host may show it in place of `text` when nothing else
	 * failed.
	 */
	brief?: string;
	/** The render sheet, or null when WebGL couldn't draw it. */
	png: string | null;
	/** The clip the sheet shows moving, when one was asked for. */
	clip?: string;
	/** What the sheet shows close up, when a view was asked for. */
	closeUp?: string;
	/** What is wrong with each clip's motion, one line each (`Clip "Walk": …`); empty when nothing is. */
	clipProblems: string[];
}

/**
 * Why a check failed. `argument` names the argument to fix when the object is
 * fine and the call asked for a clip or part it doesn't have.
 */
export interface GlbProblems {
	problems: string[];
	argument?: 'clip' | 'view';
}

/** The clip to show moving, or the part to show close up; or why there is no such thing. */
function whatToShow(
	THREE: Three,
	gltf: LoadedGlb,
	report: GlbReport,
	opts: Pick<ObjectCheckOptions, 'clip' | 'view' | 'native'>
):
	| {
			anim: AnimationClip | undefined;
			close: { bounds: Bounds; label: string; note?: string } | null;
	  }
	| GlbProblems {
	const { clip, view, native } = opts;
	const anim = clip ? gltf.animations.find((a) => a.name === clip) : undefined;
	if (clip && !anim) {
		const names = gltf.animations.map((a) => a.name);
		const none = native ? 'The object has no clips.' : 'The GLB has no clips.';
		const has = names.length ? `Clips: ${names.join(', ')}.` : none;
		return { problems: [`No clip named ${clip}. ${has}`], argument: 'clip' };
	}
	const close = view && !anim ? closeUpBounds(THREE, gltf.scene, view, report.bounds) : null;
	if (close && 'error' in close) return { problems: [close.error], argument: 'view' };
	return { anim, close };
}

/**
 * The sheet and the text for an already-inspected scene: the still sheet (or a
 * close-up) with a line per clip, or `clip`'s motion sheet and detail. Disposes
 * of the scene either way.
 */
export function describeObject(
	THREE: Three,
	gltf: LoadedGlb,
	report: GlbReport,
	opts: ObjectCheckOptions,
	normalisedFrom?: Bounds
): Pick<ObjectCheck, 'text' | 'brief' | 'png' | 'clip' | 'closeUp' | 'clipProblems'> | GlbProblems {
	const asked = whatToShow(THREE, gltf, report, opts);
	if ('problems' in asked) {
		disposeTree(gltf.scene);
		return asked;
	}
	const { anim, close } = asked;
	const clips = inspectMotion(THREE, gltf, { clips: opts.clips });
	const motion = anim && clips.find((c) => c.name === anim.name);
	const png =
		anim && motion
			? renderMotionSheet(THREE, gltf.scene, anim, motion.fastest)
			: renderSheet(THREE, gltf.scene, close?.bounds ?? report.bounds, !!close);
	disposeTree(gltf.scene);
	const clipDetail = motion ? formatClip(motion, png !== null) : undefined;
	const formatted = formatReport(report, {
		normalisedFrom,
		clipLines: formatClipLines(clips),
		clipDetail,
		clip: anim?.name
	});
	const withNote = (t: string) => (close?.note ? `${t}\n${close.note}` : t);
	const problems = clips.flatMap((c) => clipProblems(c).map((p) => `Clip "${c.name}": ${p}.`));
	const notes = clips.flatMap((c) => clipNotes(c).map((n) => `- ${c.name}: ${n}.`));
	const brief = problems.length
		? undefined
		: withNote(formatBrief(report, { normalisedFrom, clipNotes: notes, clipDetail }));
	return {
		text: withNote(formatted),
		brief,
		png,
		clip: anim?.name,
		closeUp: close?.label,
		clipProblems: problems
	};
}

/** Inspect and render a live Three.js object + clips, then dispose of it. */
export function inspectObject3d(
	THREE: Three,
	gltf: LoadedGlb,
	opts: ObjectCheckOptions = {}
): ObjectCheck | GlbProblems {
	const report = inspectGlb(THREE, gltf, {
		maxTriangles: opts.maxTriangles,
		specHeight: opts.specHeight,
		native: opts.native
	});
	if (report.problems.length) {
		disposeTree(gltf.scene);
		return { problems: report.problems };
	}
	const shown = describeObject(THREE, gltf, report, opts);
	if ('problems' in shown) return shown;
	return { report, ...shown };
}
