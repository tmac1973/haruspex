import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { PROMPTS, SEARCH_COMMIT, SEARCH_TASKS, filesLine } from './prompts.mjs';

function hasCommit() {
	try {
		execFileSync('git', ['cat-file', '-e', `${SEARCH_COMMIT}^{commit}`], { stdio: 'ignore' });
		return true;
	} catch {
		return false;
	}
}

test(
	'every accepted search path exists at the search commit',
	{ skip: !hasCommit() && `${SEARCH_COMMIT} is not in this clone` },
	() => {
		const tree = new Set(
			execFileSync('git', ['ls-tree', '-r', '--name-only', SEARCH_COMMIT], {
				encoding: 'utf8',
				maxBuffer: 64 * 1024 * 1024
			}).split('\n')
		);
		for (const [id, [, accepted]] of Object.entries(SEARCH_TASKS)) {
			for (const path of accepted) assert.ok(tree.has(path), `search-${id}: ${path}`);
		}
	}
);

test('search-memory passes a correct answer from the eval', () => {
	const root = '/tmp/model-eval/haruspex';
	const answer = [
		'Recall scores each memory by cosine similarity times a recency factor with a 90-day half-life.',
		'',
		`FILES: ${root}/src-tauri/src/db/memories.rs:320, src-tauri/src/memory/mod.rs`
	].join('\n');
	assert.deepEqual(filesLine(answer, root), [
		'src-tauri/src/db/memories.rs',
		'src-tauri/src/memory/mod.rs'
	]);
	assert.equal(PROMPTS['search-memory'].check({ answerTail: answer, root }), true);
});
