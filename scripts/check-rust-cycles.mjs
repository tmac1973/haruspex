#!/usr/bin/env node
/**
 * Static module-graph cycle checker for `src-tauri/src/` (and future workspace
 * crates). Parses non-test `crate::<mod>` references per top-level Rust module,
 * runs Tarjan's SCC algorithm, and fails if:
 *   1. Any top-level strongly connected component has size > 1 (a module cycle).
 *   2. `db` imports any non-leaf domain module.
 */

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

/** Pure leaf utility modules that `db` is allowed to depend on. */
export const DB_ALLOWED_LEAVES = new Set([
	'time_util',
	'sync_util',
	'hash_util',
	'text_util',
	'file_util',
	'ipc_util'
]);

const SKIP_ROOT_FILES = new Set(['lib.rs', 'main.rs', 'capabilities_test.rs', 'test_util.rs']);

/**
 * Strip line/block comments, string literals, and `#[cfg(test)]` blocks so
 * doc comments and unit tests never create false production dependency edges.
 */
export function stripTestAndComments(source) {
	// First pass: strip comments and strings while preserving braces/newlines.
	let out = '';
	let i = 0;
	const n = source.length;
	while (i < n) {
		const ch = source[i];
		const next = source[i + 1];
		if (ch === '/' && next === '/') {
			while (i < n && source[i] !== '\n') i++;
			continue;
		}
		if (ch === '/' && next === '*') {
			let depth = 1;
			i += 2;
			while (i < n && depth > 0) {
				if (source[i] === '/' && source[i + 1] === '*') {
					depth++;
					i += 2;
				} else if (source[i] === '*' && source[i + 1] === '/') {
					depth--;
					i += 2;
				} else {
					if (source[i] === '\n') out += '\n';
					i++;
				}
			}
			continue;
		}
		// Raw string r#"..."#
		if (ch === 'r' && (next === '"' || next === '#')) {
			let j = i + 1;
			let hashes = 0;
			while (j < n && source[j] === '#') {
				hashes++;
				j++;
			}
			if (source[j] === '"') {
				j++;
				const endSeq = '"' + '#'.repeat(hashes);
				const endIdx = source.indexOf(endSeq, j);
				if (endIdx !== -1) {
					i = endIdx + endSeq.length;
					out += '""';
					continue;
				}
			}
		}
		if (ch === '"') {
			i++;
			while (i < n && source[i] !== '"') {
				if (source[i] === '\\') i++;
				i++;
			}
			i++;
			out += '""';
			continue;
		}
		out += ch;
		i++;
	}

	// Second pass: drop `#[cfg(test)]` items (modules/functions/impls/uses),
	// and `#[cfg(all(test, …))]` ones such as Windows-only tests.
	const cfgTestRe = /#\[\s*cfg\s*\(\s*(?:test|all\s*\(\s*test\s*,[^\]]*\))\s*\)\s*\]/g;
	let result = '';
	let cursor = 0;
	for (const match of out.matchAll(cfgTestRe)) {
		const start = match.index;
		if (start < cursor) continue;
		result += out.slice(cursor, start);
		let pos = start + match[0].length;
		// Advance to the next `{` or `;`
		while (pos < out.length && out[pos] !== '{' && out[pos] !== ';') pos++;
		if (out[pos] === ';') {
			cursor = pos + 1;
		} else if (out[pos] === '{') {
			let depth = 1;
			pos++;
			while (pos < out.length && depth > 0) {
				if (out[pos] === '{') depth++;
				else if (out[pos] === '}') depth--;
				pos++;
			}
			cursor = pos;
		} else {
			cursor = out.length;
		}
	}
	result += out.slice(cursor);
	return result;
}

/** Extract top-level `crate::<mod>` targets referenced by a Rust source file. */
export function extractCrateTargets(source) {
	const clean = stripTestAndComments(source);
	const targets = new Set();

	// 1. Grouped imports: `crate::{a, b::c, d as e}`
	const groupRe = /\bcrate\s*::\s*\{([^}]*)\}/g;
	for (const m of clean.matchAll(groupRe)) {
		for (const part of m[1].split(',')) {
			const ident = part.trim().match(/^([a-zA-Z_][a-zA-Z0-9_]*)/);
			if (ident && ident[1] !== 'self' && ident[1] !== 'super') {
				targets.add(ident[1]);
			}
		}
	}

	// 2. Direct paths: `crate::foo::bar` or `use crate::foo;`
	const directRe = /\bcrate\s*::\s*([a-zA-Z_][a-zA-Z0-9_]*)/g;
	for (const m of clean.matchAll(directRe)) {
		const name = m[1];
		if (name !== 'self' && name !== 'super') targets.add(name);
	}

	return targets;
}

/** Tarjan's strongly connected components algorithm. */
export function findSccs(graph) {
	let index = 0;
	const stack = [];
	const onStack = new Set();
	const indices = new Map();
	const lowlink = new Map();
	const sccs = [];

	function strongconnect(v) {
		indices.set(v, index);
		lowlink.set(v, index);
		index++;
		stack.push(v);
		onStack.add(v);

		for (const w of graph.get(v) ?? []) {
			if (!graph.has(w)) continue;
			if (!indices.has(w)) {
				strongconnect(w);
				lowlink.set(v, Math.min(lowlink.get(v), lowlink.get(w)));
			} else if (onStack.has(w)) {
				lowlink.set(v, Math.min(lowlink.get(v), indices.get(w)));
			}
		}

		if (lowlink.get(v) === indices.get(v)) {
			const comp = [];
			while (true) {
				const w = stack.pop();
				onStack.delete(w);
				comp.push(w);
				if (w === v) break;
			}
			if (comp.length > 1) sccs.push(comp.sort());
		}
	}

	for (const v of [...graph.keys()].sort()) {
		if (!indices.has(v)) strongconnect(v);
	}
	return sccs;
}

/**
 * Analyze a map of `{ relPath -> sourceText }` under a crate's `src/` root.
 * Returns `{ graph, edges, sccs, dbViolations }`.
 */
export function analyzeRustGraph(files) {
	const knownMods = new Set();
	const modFiles = [];

	for (const [rel, text] of Object.entries(files)) {
		const norm = rel.replace(/\\/g, '/');
		const parts = norm.split('/');
		if (parts.length === 1) {
			if (SKIP_ROOT_FILES.has(parts[0]) || !parts[0].endsWith('.rs')) continue;
			const modName = parts[0].slice(0, -3);
			knownMods.add(modName);
			modFiles.push({ modName, rel: norm, text });
		} else {
			const base = parts[parts.length - 1];
			if (
				!base.endsWith('.rs') ||
				base === 'tests.rs' ||
				base === 'test_support.rs' ||
				base.endsWith('_test.rs')
			) {
				continue;
			}
			const modName = parts[0];
			knownMods.add(modName);
			modFiles.push({ modName, rel: norm, text });
		}
	}

	const graph = new Map();
	const edges = new Map(); // "from->to" => Set<relPath>
	for (const m of knownMods) graph.set(m, new Set());

	for (const { modName, rel, text } of modFiles) {
		for (const target of extractCrateTargets(text)) {
			if (target === modName || !knownMods.has(target)) continue;
			graph.get(modName).add(target);
			const key = `${modName}->${target}`;
			if (!edges.has(key)) edges.set(key, new Set());
			edges.get(key).add(rel);
		}
	}

	const sccs = findSccs(graph);
	const dbViolations = [];
	if (graph.has('db')) {
		for (const target of [...graph.get('db')].sort()) {
			if (!DB_ALLOWED_LEAVES.has(target)) {
				dbViolations.push({
					target,
					files: [...(edges.get(`db->${target}`) ?? [])].sort()
				});
			}
		}
	}

	return { graph, edges, sccs, dbViolations };
}

function walkRsFiles(rootDir, prefix = '', out = {}) {
	for (const entry of fs.readdirSync(rootDir, { withFileTypes: true })) {
		const full = path.join(rootDir, entry.name);
		const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
		if (entry.isDirectory()) {
			walkRsFiles(full, rel, out);
		} else if (entry.name.endsWith('.rs')) {
			out[rel] = fs.readFileSync(full, 'utf8');
		}
	}
	return out;
}

function main() {
	const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
	const srcDirs = [
		path.join(repoRoot, 'src-tauri', 'src'),
		path.join(repoRoot, 'src-tauri', 'crates', 'haruspex-core', 'src'),
		path.join(repoRoot, 'src-tauri', 'crates', 'haruspex-services', 'src')
	];
	const verbose = process.argv.includes('--verbose');

	let failed = false;
	for (const dir of srcDirs) {
		const files = walkRsFiles(dir);
		const { graph, edges, sccs, dbViolations } = analyzeRustGraph(files);

		if (dbViolations.length > 0) {
			failed = true;
			console.error(`check-rust-cycles: db has ${dbViolations.length} forbidden upward import(s):`);
			for (const v of dbViolations) {
				console.error(`  db -> ${v.target} (${v.files.join(', ')})`);
			}
		}

		if (sccs.length > 0) {
			failed = true;
			console.error(`check-rust-cycles: found ${sccs.length} top-level Rust cycle(s):`);
			for (const comp of sccs) {
				console.error(`  SCC (${comp.length}): ${comp.join(', ')}`);
				if (verbose) {
					const set = new Set(comp);
					for (const u of comp) {
						const targets = [...(graph.get(u) ?? [])].filter((w) => set.has(w)).sort();
						for (const w of targets) {
							const filesList = [...(edges.get(`${u}->${w}`) ?? [])].sort().join(', ');
							console.error(`    ${u} -> ${w} [${filesList}]`);
						}
					}
				}
			}
		}
	}

	if (failed) {
		process.exit(1);
	}
	console.log('check-rust-cycles: OK — 0 Rust module cycles, db is a pure leaf');
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) main();
