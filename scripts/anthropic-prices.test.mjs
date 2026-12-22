import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { applyTo, compare, describe, readList, readTable } from './anthropic-prices.mjs';

const SOURCE = `before
const PRICES: &[(&str, f64, f64, f64)] = &[
    ("claude-opus-5-5", 4.0, 20.0, 0.20),
    ("claude-haiku-5-5", 0.10, 0.50, 0.01),
];
after
`;

const model = (id, prompt, completion, read, write, overrides) => ({
	id,
	pricing: {
		prompt: String(prompt / 1e6),
		completion: String(completion / 1e6),
		input_cache_read: String(read / 1e6),
		input_cache_write: String(write / 1e6),
		...(overrides ? { overrides } : {})
	}
});
const haikuTier = [
	{
		min_prompt_tokens: 100000,
		prompt: '0.0000005',
		completion: '0.0000025',
		input_cache_read: '0.00000005'
	}
];
const opus = model('anthropic/claude-opus-5.5', 4, 20, 0.2, 5);
const haiku = model('anthropic/claude-haiku-5.5', 0.1, 0.5, 0.01, 0.125, haikuTier);
const diffOf = (...data) => compare(readTable(SOURCE), readList({ data }));

test('reads the table the app ships', () => {
	const file = new URL(
		'../src-tauri/crates/haruspex-core/src/inference/anthropic/mod.rs',
		import.meta.url
	);
	const rows = readTable(readFileSync(file, 'utf8'));
	assert.ok(rows.length > 10);
	assert.equal(new Set(rows.map((r) => r.id)).size, rows.length);
});

test('finds nothing when the prices match', () => {
	assert.deepEqual(diffOf(opus, haiku), { changed: [], added: [], problems: [] });
});

test('leaves out variants, retired models, other vendors, and rows the list lacks', () => {
	const diff = diffOf(
		opus,
		model('anthropic/claude-opus-5.5:batch', 2, 10, 0.1, 2.5),
		model('anthropic/claude-opus-4.1', 15, 75, 1.5, 18.75),
		model('openai/gpt-9', 1, 1, 1, 1)
	);
	assert.deepEqual(diff, { changed: [], added: [], problems: [] });
});

test('writes a changed price and a new model, and nothing else', () => {
	const diff = diffOf(
		model('anthropic/claude-opus-5.5', 3, 15.5, 0.125, 3.75),
		haiku,
		model('anthropic/claude-opus-6', 6, 30, 0.3, 7.5)
	);
	const out = applyTo(SOURCE, diff);
	assert.equal(
		out,
		`before
const PRICES: &[(&str, f64, f64, f64)] = &[
    ("claude-opus-6", 6.0, 30.0, 0.30),
    ("claude-opus-5-5", 3.0, 15.50, 0.125),
    ("claude-haiku-5-5", 0.10, 0.50, 0.01),
];
after
`
	);
	assert.match(describe(diff), /`claude-opus-5-5`: \$4 in.*→ \$3 in/);
	// What it wrote reads back as a match.
	assert.equal(readTable(out).length, 3);
});

test('reports what the table cannot hold', () => {
	const { problems } = diffOf(
		model('anthropic/claude-opus-5.5', 4, 20, 0.2, 8),
		model('anthropic/claude-haiku-5.5', 0.1, 0.5, 0.01, 0.125),
		model('anthropic/claude-opus-6', 6, 30, 0.3, 7.5, haikuTier),
		{ id: 'anthropic/claude-opus-7', pricing: { prompt: '0', completion: '0' } }
	);
	assert.equal(problems.length, 4);
	assert.match(problems[0], /cache write/);
	assert.match(problems[1], /long-prompt/);
	assert.match(problems[2], /long-prompt/);
	assert.match(problems[3], /missing or zero/);
});

test('fails on a table it cannot read', () => {
	assert.throws(() => readTable('nothing here'), /not found/);
	assert.throws(() => readTable(SOURCE.replace('4.0,', 'FOUR,')), /Not a price row/);
});
