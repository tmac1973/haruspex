#!/usr/bin/env node
/**
 * Compare the Claude prices Haruspex ships (`PRICES` in haruspex-core's
 * `inference/anthropic/mod.rs`) with OpenRouter's public model list.
 *
 * Anthropic publishes its prices on a page, not in its API. OpenRouter's list
 * needs no key and has carried the same prices, but nothing guarantees that:
 * a difference is a reason to look at Anthropic's page, not a new price. So
 * the weekly workflow (`.github/workflows/anthropic-prices.yml`) opens a PR
 * for a person to check, and the app never reads this list.
 *
 *   node scripts/anthropic-prices.mjs                  report; exit 1 on a difference
 *   node scripts/anthropic-prices.mjs --write <body>   update the table and write the
 *                                                      PR's text to <body>
 *
 * With --write, exits 1 only for what the table can't hold (see `compare`'s
 * `problems`), after writing whatever it can.
 */
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const TABLE = new URL(
	'../src-tauri/crates/haruspex-core/src/inference/anthropic/mod.rs',
	import.meta.url
);
const LIST_URL = 'https://openrouter.ai/api/v1/models';
const PRICING_PAGE = 'https://platform.claude.com/docs/en/about-claude/pricing';

/** On OpenRouter through other clouds, but retired on Anthropic's own API. */
const RETIRED = new Set([
	'claude-opus-4-1',
	'claude-opus-4',
	'claude-sonnet-4-5',
	'claude-sonnet-4'
]);

/** Long-prompt prices `cost_of` knows: five times as much past 100K tokens. */
const TIERS = { 'claude-haiku-5-5': { over: 100_000, times: 5 } };

const BLOCK = /(const PRICES: &\[\(&str, f64, f64, f64\)\] = &\[\n)([\s\S]*?)(\n\];)/;
const ROW = /^ {4}\("([^"]+)", ([\d.]+), ([\d.]+), ([\d.]+)\),$/;

const same = (a, b) => Math.abs(a - b) < 1e-6;
/** USD per million tokens, from OpenRouter's per-token string. */
const perMillion = (s) => Math.round(Number(s) * 1e6 * 1e6) / 1e6;
const usable = (n) => Number.isFinite(n) && n > 0;

/** The table's rows, from the Rust source. */
export function readTable(source) {
	const block = BLOCK.exec(source);
	if (!block) throw new Error('PRICES was not found in inference/anthropic/mod.rs');
	return block[2].split('\n').map((line) => {
		const m = ROW.exec(line);
		if (!m) throw new Error(`Not a price row: ${line}`);
		return { id: m[1], input: Number(m[2]), output: Number(m[3]), read: Number(m[4]) };
	});
}

/** OpenRouter's Claude models under Anthropic's ids; variants (`:batch`) left out. */
export function readList(json) {
	const rows = [];
	for (const m of json?.data ?? []) {
		const id = /^anthropic\/(claude-[a-z]+-\d+(?:\.\d+)?)$/.exec(m.id)?.[1].replace('.', '-');
		if (!id || RETIRED.has(id)) continue;
		const p = m.pricing ?? {};
		rows.push({
			id,
			input: perMillion(p.prompt),
			output: perMillion(p.completion),
			read: perMillion(p.input_cache_read),
			write: perMillion(p.input_cache_write),
			tiers: (p.overrides ?? []).map((o) => ({
				over: o.min_prompt_tokens,
				input: perMillion(o.prompt),
				output: perMillion(o.completion),
				read: perMillion(o.input_cache_read)
			}))
		});
	}
	return rows;
}

/** What the table's shape can't say about a listed model, or null. */
function problemWith(row) {
	if (![row.input, row.output, row.read, row.write].every(usable)) {
		return `${row.id}: a price is missing or zero.`;
	}
	if (!same(row.write, row.input * 1.25)) {
		return `${row.id}: a cache write is $${row.write}, not 1.25 times input ($${row.input}).`;
	}
	const known = TIERS[row.id];
	const fits =
		row.tiers.length === (known ? 1 : 0) &&
		row.tiers.every(
			(t) =>
				t.over === known.over &&
				['input', 'output', 'read'].every((k) => same(t[k], row[k] * known.times))
		);
	return fits ? null : `${row.id}: its long-prompt prices are not what \`cost_of\` applies.`;
}

/**
 * `changed` and `added` rows, and `problems`: what a person has to handle in
 * code. A row the list lacks is left alone: OpenRouter drops models Anthropic
 * still serves.
 */
export function compare(table, list) {
	const have = new Map(table.map((r) => [r.id, r]));
	const changed = [];
	const added = [];
	const problems = [];
	for (const row of list) {
		const problem = problemWith(row);
		if (problem) problems.push(problem);
		if (![row.input, row.output, row.read].every(usable)) continue;
		const old = have.get(row.id);
		if (!old) added.push(row);
		else if (!['input', 'output', 'read'].every((k) => same(old[k], row[k]))) {
			changed.push({ old, now: row });
		}
	}
	return { changed, added, problems };
}

/** A price as the table writes it: `4.0`, `0.20`, `0.125`. */
function literal(n) {
	if (Number.isInteger(n)) return `${n}.0`;
	const s = String(n);
	return s.split('.')[1].length < 2 ? n.toFixed(2) : s;
}

const rowLine = (r) =>
	`    ("${r.id}", ${literal(r.input)}, ${literal(r.output)}, ${literal(r.read)}),`;

/** The Rust source with the differences applied; new models go first. */
export function applyTo(source, { changed, added }) {
	const now = new Map(changed.map((c) => [c.now.id, c.now]));
	return source.replace(BLOCK, (_, open, rows, close) => {
		const kept = rows.split('\n').map((line) => {
			const row = now.get(ROW.exec(line)?.[1]);
			return row ? rowLine(row) : line;
		});
		return open + [...added.map(rowLine), ...kept].join('\n') + close;
	});
}

const prices = (r) => `$${r.input} in, $${r.output} out, $${r.read} cache read`;

/** The differences as Markdown list items. */
export function describe({ changed, added, problems }) {
	return [
		...changed.map((c) => `- \`${c.now.id}\`: ${prices(c.old)} → ${prices(c.now)}`),
		...added.map((r) => `- \`${r.id}\` (new): ${prices(r)}`),
		...problems.map((p) => `- Needs a code change: ${p}`)
	].join('\n');
}

function prBody(diff) {
	return `OpenRouter's Claude prices (USD per million tokens) differ from the table Haruspex ships:

${describe(diff)}

**Check each one against [Anthropic's pricing page](${PRICING_PAGE}) before merging.** OpenRouter's prices are its own and can be late or different. If Anthropic's page disagrees, close this PR: the same difference won't be proposed again.

A test in \`inference/anthropic/tests.rs\` that names a changed price needs updating here too. For a new model, also look at \`FALLBACK_MODELS\` beside the table and \`anthropic_default_effort\` in haruspex-services' \`inference.rs\`.
`;
}

async function main(args) {
	const bodyPath = args[0] === '--write' ? args[1] : null;
	if (args.length > 0 && !bodyPath) {
		throw new Error('Usage: anthropic-prices.mjs [--write <body file>]');
	}
	const res = await fetch(LIST_URL, { signal: AbortSignal.timeout(30_000) });
	if (!res.ok) throw new Error(`${LIST_URL} answered ${res.status}`);
	const list = readList(await res.json());
	// A list that changed shape must fail, not pass as "no differences".
	if (list.length < 5) throw new Error(`Only ${list.length} Claude models read from ${LIST_URL}`);

	const source = readFileSync(TABLE, 'utf8');
	const diff = compare(readTable(source), list);
	const differs = diff.changed.length + diff.added.length > 0;
	const summary = describe(diff) || `All ${list.length} listed Claude prices match.`;
	process.stdout.write(`${summary}\n`);

	if (bodyPath && differs) {
		writeFileSync(TABLE, applyTo(source, diff));
		writeFileSync(bodyPath, prBody(diff));
	}
	if (diff.problems.length > 0 || (differs && !bodyPath)) process.exitCode = 1;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) await main(process.argv.slice(2));
