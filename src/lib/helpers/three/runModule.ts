/**
 * Run a model-written Three.js module in a sandboxed frame: either export its
 * GLB with `GLTFExporter`, or (when `inspect` is passed) inspect and render
 * the live `Object3D` directly inside the frame without touching glTF.
 *
 * Modules can either follow the `export default function build(THREE, kit)`
 * contract or be normal ES modules (`import * as THREE from 'three'`, bundled
 * Three.js addons, relative project imports resolved via `modules`, and named
 * exports via `exportName`). Errors carry their line and file.
 */
import type { GlbProblems, ObjectCheck, ObjectCheckOptions } from '#lib/glb/inspectObject.ts';
import { threeKitUrl } from '#lib/helpers/three/kitUrl.ts';
import {
	LATE_MS,
	type FrameControl,
	type FrameRunner,
	type RunError
} from '#lib/helpers/three/frame.ts';

/** A run's error, with the module it came from: `'build'`, `'anim'`, or an imported file's path. */
export interface ModuleError extends RunError {
	file: string;
}

export interface ModuleRunResult {
	glb: Uint8Array | null;
	/** Present when `inspect` was passed: the direct native Three.js check result. */
	checked?: ObjectCheck | GlbProblems;
	errors: ModuleError[];
	/** Animation tracks naming a node the object doesn't have; the exporter drops them. */
	missingTracks: string[];
	/** Vertex colours outside 0..1, clamped before export (glTF allows only 0..1). */
	clamped: ClampedColours | null;
}

export interface ClampedColours {
	/** Vertices with a colour component outside 0..1. */
	count: number;
	/** The meshes they were in. */
	meshes: string[];
}

export interface ModulePageExtra {
	/** Resolved local dependencies keyed by `@hx/<relPath>` → rewritten JS source. */
	modules?: Record<string, string>;
	/** The entry module's `@hx/<relPath>` key, for circular imports back to entry. */
	entryKey?: string;
	/** Named export to invoke or inspect instead of `default` / `build`. */
	exportName?: string;
	/** When set, inspect and render the live Object3D directly instead of exporting GLB. */
	inspect?: ObjectCheckOptions;
}

export interface ModuleRunOptions extends ModulePageExtra {
	/** The sandboxed frame to run in: the app's is `runHiddenFrame`. */
	runFrame: FrameRunner;
	/** Where the page loads the kit from; defaults to this origin's (`threeKitUrl`). */
	kitUrl?: string;
	signal?: AbortSignal;
	timeoutMs?: number;
	/** An animation module's source: its `animate(THREE, object, kit)` adds clips. */
	anim?: string;
	/** The PNGs the modules use, as data URLs keyed by the path `kit.texture` is called with. */
	textures?: Record<string, string>;
}

/** The first `blob:` frame's line in a stack: WebKit `f@blob:…:12:7`, Chromium `at f (blob:…:12:7)`. */
export const LINE_PATTERN = /blob:\S*?:(\d+):(\d+)\)?\s*$/;

/** The line of the model's file an error's stack points at, or null. */
export function lineOf(stack: string | undefined): number | null {
	for (const l of (stack ?? '').split('\n')) {
		const m = LINE_PATTERN.exec(l);
		if (m) return Number(m[1]);
	}
	return null;
}

/**
 * The page's script. Written over several lines and joined into one, so it
 * may hold no `//` comment and no string literal across a line break.
 */
const RUNNER = `(function () {
	var send = function (m, transfer) { parent.postMessage(m, '*', transfer || []); };
	var pattern = ${LINE_PATTERN.toString()};
	var urlFiles = [];
	var trackUrl = function (url, file) { if (url) urlFiles.push([url, file]); return url; };
	var fileOf = function (text) {
		var s = String(text || '');
		for (var i = 0; i < urlFiles.length; i++) {
			if (s.indexOf(urlFiles[i][0]) >= 0) return urlFiles[i][1];
		}
		return 'build';
	};
	var where = function (stack) {
		var lines = String(stack || '').split('\\n');
		for (var i = 0; i < lines.length; i++) { var m = pattern.exec(lines[i]); if (m) return { line: Number(m[1]), file: fileOf(lines[i]) }; }
		return { line: null, file: 'build' };
	};
	var err = function (message, at) { send({ t: 'hx-err', kind: 'error', message: String(message).replace(/^Uncaught /, ''), line: at.line, file: at.file }); };
	var own = function (message, file) { var e = new Error(message); e.hxOwn = file || 'build'; return e; };
	var started = false;
	var end = function () { send({ t: 'hx-end' }); };
	window.addEventListener('error', function (e) {
		var fromModule = /^blob:/.test(e.filename || '');
		err(e.message, fromModule ? { line: e.lineno, file: fileOf(e.filename) } : where(e.error && e.error.stack));
	});
	window.addEventListener('unhandledrejection', function (e) {
		var r = e.reason;
		err(r && r.message ? r.message : String(r), where(r && r.stack));
	});
	var kit = window.HaruspexThreeKit;
	if (!kit) { err('The 3D kit did not load.', { line: null, file: 'build' }); end(); return; }
	var animate = async function (anim, object) {
		var fn = typeof anim.default === 'function' ? anim.default : anim.animate;
		if (typeof fn !== 'function') throw own('The animation module has no default export function animate(THREE, object, kit).', 'anim');
		var extra = await fn(kit.THREE, object, kit.kit);
		var clips = Array.isArray(extra) && extra.every(function (c) { return c && (c.isAnimationClip || Array.isArray(c.tracks)); });
		if (!clips) throw own('animate() must return an array of AnimationClip.', 'anim');
		return extra;
	};
	var sizes = { quaternion: 4, position: 3, scale: 3 };
	var trackFault = function (clip, t) {
		var times = t.times || [], values = t.values || [], n = times.length;
		var at = 'Clip "' + clip.name + '", track ' + t.name + ': ';
		if (!n) return at + 'it has no keys.';
		var size = sizes[String(t.name).split('.').pop()] || 0;
		if (size && values.length !== n * size) return at + n + ' times but ' + values.length + ' values, and each time takes ' + size + ' (' + n * size + ' in all). Give it one key per time.';
		if (!size && values.length % n) return at + n + ' times but ' + values.length + ' values, not a whole number per time.';
		for (var i = 0; i < n; i++) {
			if (!isFinite(times[i])) return at + 'a time is not a number.';
			if (i && times[i] < times[i - 1]) return at + 'its times go backwards at ' + times[i] + ' s; keep them in order.';
		}
		for (var j = 0; j < values.length; j++) if (!isFinite(values[j])) return at + 'value ' + j + ' is not a number (NaN or Infinity).';
		return null;
	};
	var clipFault = function (clip) {
		if (!isFinite(clip.duration)) return 'Clip "' + clip.name + '": its duration is not a number.';
		var tracks = clip.tracks || [];
		for (var i = 0; i < tracks.length; i++) { var f = trackFault(clip, tracks[i]); if (f) return f; }
		return null;
	};
	var isRunnable = function (v) { return typeof v === 'function' || (v && v.isObject3D); };
	var pickTarget = function (mod) {
		var want = window.__hxExport;
		if (want) {
			if (!(want in mod) || !isRunnable(mod[want])) throw own('The module has no exported function or Object3D named "' + want + '".');
			return mod[want];
		}
		if (isRunnable(mod.default)) return mod.default;
		if (isRunnable(mod.build)) return mod.build;
		var names = Object.keys(mod).filter(function (k) { return k !== 'default' && isRunnable(mod[k]); });
		if (names.length === 1) return mod[names[0]];
		if (names.length > 1) throw own('The module has no default or build export. Pass export with one of: ' + names.join(', ') + '.');
		throw own('The module has no default export function build(THREE, kit).');
	};
	window.__hxRun = async function (mod, anim) {
		started = true;
		try {
			var target = pickTarget(mod);
			var out = typeof target === 'function' ? await target(kit.THREE, kit.kit) : target;
			var object = out && out.isObject3D ? out : out && (out.object || out.scene);
			var animations = out && out.isObject3D
				? (Array.isArray(out.animations) ? out.animations.slice() : [])
				: ((out && out.animations) || []).slice();
			if (!object || !object.isObject3D) throw own('build() must return an Object3D or { object, animations }.');
			if (anim) {
				var extra = await animate(anim, object);
				extra.forEach(function (c) { if (animations.some(function (b) { return b.name === c.name; })) throw own('Clip "' + c.name + '" comes from both modules.', 'anim'); });
				animations = animations.concat(extra);
			}
			/* A track whose values don't match its times crashes the exporter with a bare 'Invalid array length': name it first. */
			animations.forEach(function (clip) { var f = clipFault(clip); if (f) throw own(f, extra && extra.indexOf(clip) >= 0 ? 'anim' : 'build'); });
			var PB = kit.THREE.PropertyBinding; var missing = [];
			animations.forEach(function (clip) { (clip.tracks || []).forEach(function (t) { if (!PB.findNode(object, PB.parseTrackName(t.name).nodeName) && missing.indexOf(t.name) < 0) missing.push(t.name); }); });
			if (missing.length) send({ t: 'hx-missing', tracks: missing });
			if (window.__hxInspect) {
				if (typeof kit.inspectObject !== 'function') throw own('The 3D kit does not support native Three.js inspection. Rebuild static/helpers/three-kit.js.');
				var checked = kit.inspectObject(object, animations, window.__hxInspect);
				send({ t: 'hx-checked', result: checked });
				return;
			}
			/* glTF holds vertex colours to 0..1 (three draws past it): clamp, and say where. */
			var seenColour = new Set(); var clamped = 0; var clampedIn = [];
			object.traverse(function (o) {
				var c = o.geometry && o.geometry.attributes && o.geometry.attributes.color;
				if (!c || !(c.array instanceof Float32Array) || seenColour.has(c)) return;
				seenColour.add(c);
				var a = c.array, k = c.itemSize, n = 0;
				for (var i = 0; i < a.length; i += k) {
					var out = false;
					for (var j = i; j < i + k; j++) { if (a[j] > 1) { a[j] = 1; out = true; } else if (a[j] < 0) { a[j] = 0; out = true; } }
					if (out) n++;
				}
				if (n) { clamped += n; c.needsUpdate = true; clampedIn.push(o.name || o.type); }
			});
			if (clamped) send({ t: 'hx-clamped', count: clamped, meshes: clampedIn });
			var glb;
			try { glb = await new kit.GLTFExporter().parseAsync(object, { binary: true, animations: animations }); }
			catch (e) { throw own('The GLB export failed: ' + (e && e.message ? e.message : String(e)) + '. Look for a geometry attribute or clip track whose length is wrong.'); }
			send({ t: 'hx-glb', bytes: glb }, [glb]);
		} catch (e) {
			err(e && e.message ? e.message : String(e), e && e.hxOwn ? { line: null, file: e.hxOwn } : where(e && e.stack));
			end();
		}
	};
	var blob = function (code) { return URL.createObjectURL(new Blob([code], { type: 'text/javascript' })); };
	var srcUrl = trackUrl(blob(window.__hxSource), 'build');
	var animUrl = typeof window.__hxAnim === 'string' ? trackUrl(blob(window.__hxAnim), 'anim') : null;
	var installImportMap = function () {
		var tKeys = Object.keys(kit.THREE || {}).filter(function (k) { return /^[A-Za-z_$][A-Za-z0-9_$]*$/.test(k) && k !== 'default'; });
		var threeUrl = blob('var T = window.HaruspexThreeKit.THREE; export default T; ' + tKeys.map(function (k) { return 'export var ' + k + ' = T[' + JSON.stringify(k) + '];'; }).join(' '));
		var rounded = blob('export var RoundedBoxGeometry = window.HaruspexThreeKit.kit.RoundedBoxGeometry;');
		var convex = blob('export var ConvexGeometry = window.HaruspexThreeKit.kit.ConvexGeometry;');
		var parametric = blob('export var ParametricGeometry = window.HaruspexThreeKit.kit.ParametricGeometry;');
		var utils = blob('var k = window.HaruspexThreeKit.kit; export var mergeGeometries = k.mergeGeometries; export var mergeVertices = k.mergeVertices;');
		var imports = {
			'three': threeUrl,
			'three/addons/geometries/RoundedBoxGeometry.js': rounded,
			'three/examples/jsm/geometries/RoundedBoxGeometry.js': rounded,
			'three/addons/geometries/ConvexGeometry.js': convex,
			'three/examples/jsm/geometries/ConvexGeometry.js': convex,
			'three/addons/geometries/ParametricGeometry.js': parametric,
			'three/examples/jsm/geometries/ParametricGeometry.js': parametric,
			'three/addons/utils/BufferGeometryUtils.js': utils,
			'three/examples/jsm/utils/BufferGeometryUtils.js': utils
		};
		if (window.__hxEntryKey) imports[window.__hxEntryKey] = srcUrl;
		var mods = window.__hxModules || {};
		var modKeys = Object.keys(mods);
		for (var i = 0; i < modKeys.length; i++) {
			var id = modKeys[i];
			imports[id] = trackUrl(blob(mods[id]), id.replace(/^@hx\\//, ''));
		}
		var im = document.createElement('script');
		im.type = 'importmap';
		im.textContent = JSON.stringify({ imports: imports });
		document.head.appendChild(im);
	};
	var load = function () {
		installImportMap();
		var s = document.createElement('script');
		s.type = 'module';
		s.src = blob(animUrl
			? 'import * as mod from "' + srcUrl + '"; import * as anim from "' + animUrl + '"; window.__hxRun(mod, anim);'
			: 'import * as mod from "' + srcUrl + '"; window.__hxRun(mod);');
		var after = function () { if (!started) end(); };
		s.addEventListener('load', after);
		s.addEventListener('error', function () { err('The module did not load.', { line: null, file: 'build' }); after(); });
		document.head.appendChild(s);
	};
	var decode = async function (path, url) {
		var T = kit.THREE;
		var bitmap = await createImageBitmap(await (await fetch(url)).blob());
		var canvas = document.createElement('canvas');
		canvas.width = bitmap.width;
		canvas.height = bitmap.height;
		canvas.getContext('2d').drawImage(bitmap, 0, 0);
		var t = new T.CanvasTexture(canvas);
		t.name = path;
		t.colorSpace = T.SRGBColorSpace;
		t.wrapS = t.wrapT = T.RepeatWrapping;
		return t;
	};
	var textures = window.__hxTextures || {};
	var paths = Object.keys(textures);
	if (!paths.length) { load(); return; }
	(async function () {
		var made = {};
		for (var i = 0; i < paths.length; i++) {
			try { made[paths[i]] = await decode(paths[i], textures[paths[i]]); }
			catch (e) { err('Texture ' + paths[i] + ' could not be decoded.', { line: null, file: 'build' }); end(); return; }
		}
		kit.setTextures(made);
		load();
	})();
})();`.replace(/\n\s*/g, ' ');

/** `value` as JSON that can sit in a script tag: `<` escaped so it can't end the tag. */
function scriptJson(value: unknown): string {
	return JSON.stringify(value).replace(/</g, '\\u003c');
}

/**
 * The page that runs `source` (and `animSource`), with the kit loaded from the
 * app's origin and `textures` (path → PNG data URL) for `kit.texture`.
 */
export function modulePage(
	source: string,
	kitUrl = threeKitUrl(),
	animSource?: string,
	textures: Record<string, string> = {},
	extra: ModulePageExtra = {}
): string {
	return [
		'<!doctype html><html><head><meta charset="utf-8">',
		`<script src="${kitUrl}"></script>`,
		`<script>window.__hxSource = ${scriptJson(source)};</script>`,
		`<script>window.__hxAnim = ${scriptJson(animSource ?? null)};</script>`,
		`<script>window.__hxTextures = ${scriptJson(textures)};</script>`,
		`<script>window.__hxModules = ${scriptJson(extra.modules ?? {})};</script>`,
		`<script>window.__hxEntryKey = ${scriptJson(extra.entryKey ?? null)};</script>`,
		`<script>window.__hxExport = ${scriptJson(extra.exportName ?? null)};</script>`,
		`<script>window.__hxInspect = ${scriptJson(extra.inspect ?? null)};</script>`,
		`<script>${RUNNER}</script>`,
		'</head><body></body></html>'
	].join('\n');
}

function pushFrameError(data: Record<string, unknown>, result: ModuleRunResult): void {
	const line = typeof data.line === 'number' && data.line > 0 ? data.line : null;
	const file = typeof data.file === 'string' && data.file ? data.file : 'build';
	result.errors.push({ kind: 'error', message: String(data.message ?? ''), line, file });
}

function handleFrameMessage(
	data: Record<string, unknown>,
	result: ModuleRunResult,
	ctl: FrameControl,
	settle: (ctl: FrameControl) => void
): void {
	if (data.t === 'hx-err') return pushFrameError(data, result);
	if (data.t === 'hx-missing' && Array.isArray(data.tracks)) {
		result.missingTracks = data.tracks.map(String);
	} else if (data.t === 'hx-clamped' && typeof data.count === 'number') {
		result.clamped = {
			count: data.count,
			meshes: Array.isArray(data.meshes) ? data.meshes.map(String) : []
		};
	} else if (data.t === 'hx-checked' && data.result && typeof data.result === 'object') {
		result.checked = data.result as ObjectCheck | GlbProblems;
		settle(ctl);
	} else if (data.t === 'hx-glb' && data.bytes instanceof ArrayBuffer) {
		result.glb = new Uint8Array(data.bytes);
		settle(ctl);
	} else if (data.t === 'hx-end') {
		settle(ctl);
	}
}

/** Run a build module; resolves with its GLB or native check result, or errors. */
export async function runBuildModule(
	source: string,
	opts: ModuleRunOptions
): Promise<ModuleRunResult> {
	const {
		runFrame,
		kitUrl = threeKitUrl(),
		signal,
		timeoutMs = 45_000,
		anim,
		textures,
		modules,
		entryKey,
		exportName,
		inspect
	} = opts;
	const result: ModuleRunResult = { glb: null, errors: [], missingTracks: [], clamped: null };
	const settle = (ctl: FrameControl) => {
		ctl.clearDeadline();
		ctl.later(LATE_MS, () => ctl.done());
	};
	const html = modulePage(source, kitUrl, anim, textures, {
		modules,
		entryKey,
		exportName,
		inspect
	});
	await runFrame(html, {
		signal,
		timeoutMs,
		onTimeout: (ctl) => {
			result.errors.push({
				kind: 'timeout',
				message: `Timed out after ${Math.round(timeoutMs / 1000)} s waiting for build() to return.`,
				line: null,
				file: 'build'
			});
			ctl.done();
		},
		onMessage: (data, ctl) => handleFrameMessage(data, result, ctl, settle)
	});
	return result;
}
