/**
 * Resolve static ES module imports (`import ... from`, `export ... from`,
 * `import '...'`) for `check_3d` modules. Relative imports are read from the
 * project folder and rewritten to `@hx/<relPath>` (preserving line numbers) so
 * the sandboxed iframe can resolve them through its import map; `three` and
 * bundled three addons stay as bare specifiers mapped to `HaruspexThreeKit`.
 */
import { texturePath } from '#lib/helpers/three/textures.ts';
import { resolveShellPath } from '#lib/utils/shellPath.ts';

/** Most local modules one `check_3d` run will load, entry included. */
export const MAX_MODULES = 32;

/** Bare specifiers provided by `HaruspexThreeKit`'s import map. */
export const BUNDLED_IMPORTS: ReadonlySet<string> = new Set([
	'three',
	'three/addons/geometries/RoundedBoxGeometry.js',
	'three/examples/jsm/geometries/RoundedBoxGeometry.js',
	'three/addons/geometries/ConvexGeometry.js',
	'three/examples/jsm/geometries/ConvexGeometry.js',
	'three/addons/geometries/ParametricGeometry.js',
	'three/examples/jsm/geometries/ParametricGeometry.js',
	'three/addons/utils/BufferGeometryUtils.js',
	'three/examples/jsm/utils/BufferGeometryUtils.js'
]);

/**
 * Matches comments and string literals (skipped) OR static import/export
 * statements with their specifier literal (captured in groups 2..4).
 */
const IMPORT_SCAN =
	/(\/\/[^\n]*|\/\*[\s\S]*?\*\/|'(?:\\.|[^'\\\n])*'|"(?:\\.|[^"\\\n])*"|`(?:\\.|[^`\\])*`)|(\b(?:import|export)\b\s*(?:(?:[A-Za-z0-9_$*,\s]|\{[^}]*\})+\bfrom\s*)?)(['"])([^'"\n]+)\3/g;

export interface ModuleReader {
	read(path: string): Promise<number[]>;
	cwd: string | null;
}

export type ResolvedGraph =
	| {
			/** Entry module source with relative specifiers rewritten to `@hx/...`. */
			source: string;
			/** Imported local modules keyed by `@hx/<relPath>` → rewritten source. */
			modules: Record<string, string>;
			/** All loaded sources (entry + imports), for scanning `kit.texture`. */
			allSources: string[];
	  }
	| { refused: string };

function dirOf(path: string): string {
	const i = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
	return i < 0 ? '' : i === 0 ? '/' : path.slice(0, i);
}

const decode = (bytes: number[]) => new TextDecoder().decode(new Uint8Array(bytes));

/** Candidate relative paths to try for an import specifier. */
function candidates(rel: string): string[] {
	if (/\.[A-Za-z0-9]+$/.test(rel)) return [rel];
	return [rel, `${rel}.js`, `${rel}.mjs`, `${rel}/index.js`, `${rel}/index.mjs`];
}

/** Try reading a relative module inside `cwd`, resolving extensionless paths. */
async function readRelative(
	fromPath: string,
	spec: string,
	io: ModuleReader
): Promise<{ path: string; source: string } | { refused: string }> {
	const joined = texturePath(dirOf(fromPath), spec);
	if (joined === null) {
		return { refused: `${fromPath}: import "${spec}" climbs outside the working folder.` };
	}
	const root = io.cwd?.replace(/[/\\]+$/, '');
	for (const rel of candidates(joined)) {
		const full = resolveShellPath(rel, io.cwd);
		if (root && full !== root && !full.startsWith(`${root}/`)) {
			return { refused: `${fromPath}: import "${spec}" must be inside the working folder.` };
		}
		try {
			const bytes = await io.read(full);
			return { path: rel, source: decode(bytes) };
		} catch {
			// Try the next candidate extension.
		}
	}
	return { refused: `${fromPath}: could not find imported module "${spec}".` };
}

/** Extract static import/export specifiers from `source`, ignoring comments and strings. */
export function scanImports(source: string): string[] {
	const out: string[] = [];
	IMPORT_SCAN.lastIndex = 0;
	for (const m of source.matchAll(IMPORT_SCAN)) {
		if (m[4] !== undefined) out.push(m[4]);
	}
	return out;
}

/** Rewrite static import/export specifiers in `source` using `map`, keeping line numbers. */
export function rewriteImports(source: string, map: ReadonlyMap<string, string>): string {
	if (!map.size) return source;
	IMPORT_SCAN.lastIndex = 0;
	return source.replace(IMPORT_SCAN, (whole, skip, prefix, quote, spec) => {
		if (skip !== undefined || spec === undefined) return whole;
		const next = map.get(spec);
		return next !== undefined ? `${prefix}${quote}${next}${quote}` : whole;
	});
}

/**
 * Resolve all static imports starting from `entryPath` (with source `entrySource`).
 * Returns rewritten entry source and all local dependencies, or `{ refused }`.
 */
export async function resolveModuleGraph(
	entryPath: string,
	entrySource: string,
	io: ModuleReader,
	existing: Record<string, string> = {}
): Promise<ResolvedGraph> {
	const modules: Record<string, string> = { ...existing };
	const allSources: string[] = [entrySource];
	const visited = new Set<string>(Object.keys(existing).map((k) => k.replace(/^@hx\//, '')));
	visited.add(entryPath);

	const walk = async (filePath: string, src: string): Promise<string | { refused: string }> => {
		const replacements = new Map<string, string>();
		for (const spec of scanImports(src)) {
			if (BUNDLED_IMPORTS.has(spec)) continue;
			if (!spec.startsWith('./') && !spec.startsWith('../')) {
				return {
					refused: `${filePath} imports "${spec}", which is not available in check_3d (only "three", bundled three addons, and relative project files).`
				};
			}
			const got = await readRelative(filePath, spec, io);
			if ('refused' in got) return got;
			const key = `@hx/${got.path}`;
			replacements.set(spec, key);
			if (visited.has(got.path)) continue;
			if (visited.size >= MAX_MODULES) {
				return { refused: `check_3d loads at most ${MAX_MODULES} local modules in one run.` };
			}
			visited.add(got.path);
			allSources.push(got.source);
			const rewritten = await walk(got.path, got.source);
			if (typeof rewritten !== 'string') return rewritten;
			modules[key] = rewritten;
		}
		return rewriteImports(src, replacements);
	};

	const rewrittenEntry = await walk(entryPath, entrySource);
	if (typeof rewrittenEntry !== 'string') return rewrittenEntry;
	return { source: rewrittenEntry, modules, allSources };
}
