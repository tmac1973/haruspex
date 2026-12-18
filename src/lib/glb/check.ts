/**
 * Everything a tool does with GLB bytes before it reports: load, inspect,
 * normalise when asked, check the clips, draw the sheet (or one clip's
 * motion sheet) and write the report's text. `check_3d` comes through here.
 */
import {
	describeObject,
	type GlbProblems,
	type ObjectCheck,
	type ObjectCheckOptions
} from '#lib/glb/inspectObject.ts';
import { disposeTree, loadGlb } from '#lib/glb/load.ts';
import { normaliseGlb, type NormaliseOptions } from '#lib/glb/normalise.ts';
import { inspectGlb, type Bounds } from '#lib/glb/report.ts';
import { validateGlb } from '#lib/glb/validate.ts';

export type { GlbProblems };

export interface CheckOptions extends NormaliseOptions, ObjectCheckOptions {}

export interface GlbCheck extends ObjectCheck {
	/** The GLB to write: the input, or its normalised copy. */
	bytes: Uint8Array;
	/** The bounds before normalisation, when it was asked for. */
	normalisedFrom?: Bounds;
	/**
	 * The glTF validator's issues, one line per kind; empty when it found none.
	 * Not run for a clip's motion sheet: the file is the one the still check saw.
	 */
	invalid: string[];
}

/** Check GLB bytes; `problems` when they fail (no GLB to write). */
export async function checkGlb(
	bytes: Uint8Array,
	opts: CheckOptions = {}
): Promise<GlbCheck | GlbProblems> {
	let loaded = await loadGlb(bytes);
	if ('error' in loaded) return { problems: [loaded.error] };
	const inspect = { maxTriangles: opts.maxTriangles, specHeight: opts.specHeight };
	let report = inspectGlb(loaded.THREE, loaded.gltf, inspect);
	if (report.problems.length) {
		disposeTree(loaded.gltf.scene);
		return { problems: report.problems };
	}
	let normalisedFrom: Bounds | undefined;
	if (opts.height !== undefined || opts.ground) {
		const n = await normaliseGlb(loaded.THREE, loaded.gltf, opts);
		disposeTree(loaded.gltf.scene);
		if ('error' in n) return { problems: [n.error] };
		bytes = n.bytes;
		normalisedFrom = n.before;
		loaded = await loadGlb(bytes);
		if ('error' in loaded) return { problems: [loaded.error] };
		report = inspectGlb(loaded.THREE, loaded.gltf, inspect);
	}
	const shown = describeObject(loaded.THREE, loaded.gltf, report, opts, normalisedFrom);
	if ('problems' in shown) return shown;
	const invalid = opts.clip ? [] : (await validateGlb(bytes)).lines;
	const text = invalid.length
		? `${shown.text}\nglTF validation (other engines reject or mis-draw these):\n${invalid.join('\n')}`
		: shown.text;
	// A file the validator faults is no clean pass: no brief.
	const brief = invalid.length ? undefined : shown.brief;
	return { bytes, report, normalisedFrom, ...shown, text, brief, invalid };
}
