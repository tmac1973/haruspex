/**
 * `check_3d` without its host: the arguments, the build or the file, the
 * check and the reply's text. The app's tool (`#lib/agent/tools/check-3d.ts`)
 * and any other host supply the files, the sandboxed frame and the way the
 * model sees the sheet (`Check3dHost`). No model, no network, no Tauri.
 */
import { checkGlb, type GlbCheck, type GlbProblems } from '#lib/glb/check.ts';
import { diffLine, parseSnapshot, snapshotOf } from '#lib/glb/checkDiff.ts';
import type { ClipFlags } from '#lib/glb/motion.ts';
import type { GlbReport } from '#lib/glb/report.ts';
import {
	CHECK_3D_DESCRIPTION,
	CHECK_3D_PARAMETERS,
	parseCheck3dArgs,
	type ParsedCheck3dArgs
} from '#lib/helpers/three/callArgs.ts';
import type { FrameRunner } from '#lib/helpers/three/frame.ts';
import type { ClampedColours } from '#lib/helpers/three/runModule.ts';
import { MODEL_FILE as MODEL, MODULE_FILE as MODULE } from '#lib/helpers/three/output.ts';
import {
	clampedLine,
	closeUpNote,
	errorLines,
	failed,
	loadModuleRun,
	missingLine,
	MOTION_NOTE,
	readFile,
	runFailure,
	SHEET_NOTE,
	type LoadIo
} from '#lib/helpers/three/load.ts';
import { resolveShellPath } from '#lib/utils/shellPath.ts';

export { CHECK_3D_DESCRIPTION, CHECK_3D_PARAMETERS };

/**
 * The argument a host that keeps history passes the last check of the same
 * file under (`HISTORY_ARG` in haruspex-core's `tools/check3d_history.rs`):
 * its snapshot, or null when there was none. Present, it asks for the new
 * snapshot back, on the reply's last line after `STATE_MARKER`, which the host
 * takes off before anyone reads the text.
 */
export const HISTORY_ARG = '__haruspex_last_check';
/** What the snapshot line starts with (`STATE_MARKER` in core). */
export const STATE_MARKER = '\n[check_3d state] ';

/** What a call knows about the last check of its file. */
interface History {
	/** Whether the host keeps history, and so wants the snapshot back. */
	keeps: boolean;
	last: ReturnType<typeof parseSnapshot>;
}

/**
 * The report a passing call gives: the brief one when nothing failed, the
 * diff since the last check after its first line, and for a host that keeps
 * history the new snapshot.
 */
function withHistory(
	lines: string[],
	report: GlbReport,
	full: string,
	brief: string | undefined,
	ok: boolean,
	history: History
): string {
	const body = ok && brief ? brief : full;
	const [first, ...rest] = lines;
	if (!history.keeps) return [first, ...rest.map((l) => (l === full ? body : l))].join('\n');
	const now = snapshotOf(report);
	const diff = history.last ? [diffLine(history.last, now)] : [];
	const text = [first, ...diff, ...rest.map((l) => (l === full ? body : l))].join('\n');
	return `${text}${STATE_MARKER}${JSON.stringify(now)}`;
}

/** What a host gives a call: its files, its frame and its model's eyes. */
export interface Check3dHost {
	/** A file's bytes, by its resolved path; throws when it can't. */
	read(path: string): Promise<number[]>;
	/** Write the GLB to its resolved path; the refusal, or null. */
	write(path: string, bytes: Uint8Array): Promise<string | null>;
	/**
	 * Why the turn may not write this resolved path at all, or null. A refused
	 * GLB is not written, and the call still reports on the model. Async for a
	 * host that has to ask (the headless runner asks the app).
	 */
	writeLimit?(path: string): string | null | Promise<string | null>;
	/** The folder paths resolve against; null leaves them as given. */
	cwd: string | null;
	/** The sandboxed frame build modules run in. */
	runFrame: FrameRunner;
	/** Show the sheet to the model, if it can see; whether it did. */
	attachSheet(path: string, png: string): boolean;
	onProgress?(stage: string): void;
	signal?: AbortSignal;
}

/**
 * A call's reply: an error the host marks as one, or text and the sheet.
 * `ok` is true when the report has no error lines: it built, the GLB check
 * passed, no track names a missing node, the glTF validator found nothing and
 * no clip has a motion problem. Warnings (floating parts, a height off spec)
 * don't count. `problems` are those error lines.
 */
export type Check3dReply =
	{ error: string } | { text: string; ok: boolean; problems: string[]; png?: string };

/** A .gltf that points at files beside it, which this can't follow. */
function externalGltf(bytes: number[]): boolean {
	try {
		const json = JSON.parse(new TextDecoder().decode(new Uint8Array(bytes))) as {
			buffers?: { uri?: string }[];
			images?: { uri?: string }[];
		};
		return [...(json.buffers ?? []), ...(json.images ?? [])].some(
			(x) => typeof x.uri === 'string' && !x.uri.startsWith('data:')
		);
	} catch {
		return false;
	}
}

interface Source {
	glb: Uint8Array;
	/** A module's tracks that name a node it doesn't have. */
	missing: string[];
	clamped: ClampedColours | null;
	/** An animation module beside the build module that wasn't passed as `anim`. */
	animBeside: string | null;
}

/** The GLB bytes to check: a module's export, or the file itself. */
async function source(a: ParsedCheck3dArgs, host: Check3dHost): Promise<Source | Check3dReply> {
	const io: LoadIo = { read: host.read, cwd: host.cwd, runFrame: host.runFrame };
	if (MODEL.test(a.path)) {
		const got = await readFile(a.path, io);
		if ('refused' in got) return { error: got.refused };
		if (/\.gltf$/i.test(a.path) && externalGltf(got.bytes)) {
			return { error: 'Export it as .glb, or embed its buffers and images in the .gltf.' };
		}
		return { glb: new Uint8Array(got.bytes), missing: [], clamped: null, animBeside: null };
	}
	host.onProgress?.('Building');
	const run = await loadModuleRun({ build: a.path, anim: a.anim }, io, host.signal, {
		exportName: a.exportName
	});
	if ('refused' in run) return { error: run.refused };
	if (run.errors.length || !run.glb) {
		const problems = errorLines(run.errors, a.anim);
		return {
			text: runFailure(run.errors, { build: a.path, anim: a.anim }),
			ok: false,
			problems: problems.length ? problems : ['- build() exported nothing.']
		};
	}
	const animBeside = a.anim === undefined ? await animModuleBeside(a.path, io) : null;
	return { glb: run.glb, missing: run.missing, clamped: run.clamped, animBeside };
}

/**
 * `knight.anim.js` (or `knight_anim.js`, `knight-anim.js`) beside `knight.js`,
 * when it exists.
 */
async function animModuleBeside(build: string, io: LoadIo): Promise<string | null> {
	for (const sep of ['.', '_', '-']) {
		const beside = build.replace(/\.(m?js)$/i, `${sep}anim.$1`);
		if (beside === build) return null;
		if ('bytes' in (await readFile(beside, io))) return beside;
	}
	return null;
}

/** Run one `check_3d` call in native Three.js mode (`glb: false`). */
async function runNative3d(
	a: ParsedCheck3dArgs,
	host: Check3dHost,
	history: History
): Promise<Check3dReply> {
	const io: LoadIo = { read: host.read, cwd: host.cwd, runFrame: host.runFrame };
	host.onProgress?.('Checking');
	const run = await loadModuleRun({ build: a.path, anim: a.anim }, io, host.signal, {
		exportName: a.exportName,
		inspect: {
			maxTriangles: a.opts.maxTriangles,
			clip: a.opts.clip,
			view: a.opts.view,
			specHeight: a.opts.specHeight,
			clips: a.opts.clips
		}
	});
	if ('refused' in run) return { error: run.refused };
	if (run.errors.length || !run.checked) {
		const problems = errorLines(run.errors, a.anim);
		return {
			text: runFailure(run.errors, { build: a.path, anim: a.anim }),
			ok: false,
			problems: problems.length ? problems : ['- build() returned nothing.']
		};
	}
	if ('problems' in run.checked) {
		const problems = run.checked.problems.map((p) => `- ${p}`);
		return { text: checkFailed(run.checked, a.path), ok: false, problems };
	}
	const checked = run.checked;
	const animBeside = a.anim === undefined ? await animModuleBeside(a.path, io) : null;
	const sees = checked.png !== null && host.attachSheet(a.path, checked.png);
	const lines = [
		`Checked ${a.path} (native Three.js, no GLB written).`,
		...missingLine(run.missing),
		checked.text,
		...unknownClipsLine(a.opts.clips, checked.report, true),
		...animBesideLine(animBeside, checked.report),
		...(sees ? [sheetNote(checked)] : [])
	];
	const problems = [
		...missingLine(run.missing).map((l) => `- ${l}`),
		...(checked.clipProblems ?? []).map((l) => `- ${l}`)
	];
	const ok = problems.length === 0;
	return {
		text: withHistory(lines, checked.report, checked.text, checked.brief, ok, history),
		ok,
		problems,
		png: checked.png ?? undefined
	};
}

/** Assemble the GLB-mode reply once `checkGlb` and `writeGlb` have succeeded. */
function glbReply(
	a: ParsedCheck3dArgs,
	got: Source,
	checked: GlbCheck,
	line: string,
	sheetPath: string,
	host: Check3dHost,
	history: History
): Check3dReply {
	const sees = checked.png !== null && host.attachSheet(sheetPath, checked.png);
	const lines = [
		line,
		...missingLine(got.missing),
		...clampedLine(got.clamped),
		checked.text,
		...unknownClipsLine(a.opts.clips, checked.report),
		...animBesideLine(got.animBeside, checked.report),
		...(sees ? [sheetNote(checked)] : [])
	];
	const problems = [
		...missingLine(got.missing).map((l) => `- ${l}`),
		...(checked.invalid ?? []),
		...(checked.clipProblems ?? []).map((l) => `- ${l}`)
	];
	const ok = problems.length === 0;
	return {
		text: withHistory(lines, checked.report, checked.text, checked.brief, ok, history),
		ok,
		problems,
		png: checked.png ?? undefined
	};
}

/** Run one `check_3d` call. */
export async function runCheck3d(
	args: Record<string, unknown>,
	host: Check3dHost
): Promise<Check3dReply> {
	const { [HISTORY_ARG]: last, ...rest } = args;
	const history: History = { keeps: HISTORY_ARG in args, last: parseSnapshot(last) };
	const a = parseCheck3dArgs(rest);
	if (typeof a === 'string') return { error: a };
	if (a.native) return runNative3d(a, host, history);
	const got = await source(a, host);
	if ('error' in got || 'text' in got) return got;

	host.onProgress?.('Checking');
	const checked = await checkGlb(got.glb, a.opts);
	if ('problems' in checked) {
		const problems = checked.problems.map((p) => `- ${p}`);
		return { text: checkFailed(checked, a.path), ok: false, problems };
	}

	const target = MODULE.test(a.path) || checked.normalisedFrom ? a.out : undefined;
	const wrote = await writeGlb(a.path, target, checked.bytes, host);
	if ('error' in wrote) return wrote;
	return glbReply(a, got, checked, wrote.line, target ?? a.path, host, history);
}

/**
 * Write the GLB to `target`, when the call has one: the report's first line
 * (what was written, or why the turn may not write it), or the write's error.
 */
async function writeGlb(
	path: string,
	target: string | undefined,
	bytes: Uint8Array,
	host: Check3dHost
): Promise<{ line: string } | { error: string }> {
	if (!target) return { line: `Checked ${path} (nothing written).` };
	const resolved = resolveShellPath(target, host.cwd);
	const limited = await host.writeLimit?.(resolved);
	if (limited) return { line: `Did not write ${target}: ${limited}` };
	const refused = await host.write(resolved, bytes);
	return refused ? { error: refused } : { line: `Wrote ${target}.` };
}

/** What a failed check says: its problems, and the argument or file to fix. */
function checkFailed(checked: GlbProblems, path: string): string {
	const fix = checked.argument ? `the ${checked.argument} argument` : path;
	return failed(
		checked.problems.map((p) => `- ${p}`),
		fix
	);
}

/** The line naming `clips` entries the model has no clip for, so a typo isn't silently ignored. */
function unknownClipsLine(
	flags: Record<string, ClipFlags> | undefined,
	report: GlbReport,
	native = false
): string[] {
	if (!flags) return [];
	const has = new Set(report.animations.map((a) => a.name));
	const unknown = Object.keys(flags).filter((n) => !has.has(n));
	const noun = native ? 'the object' : 'the GLB';
	return unknown.length
		? [`clips names ${unknown.join(', ')}, which ${noun} has no clip for.`]
		: [];
}

/** The line pointing at an unpassed animation module, when the GLB came out with no clips. */
function animBesideLine(beside: string | null, report: GlbReport): string[] {
	if (!beside || report.animations.length > 0) return [];
	return [`${beside} was not passed: add anim: "${beside}" to check its clips.`];
}

/** What the attached sheet is: the motion sheet, a close-up, or the render sheet. */
function sheetNote(checked: { clip?: string; closeUp?: string }): string {
	if (checked.clip) return MOTION_NOTE;
	return checked.closeUp ? closeUpNote(checked.closeUp) : SHEET_NOTE;
}
