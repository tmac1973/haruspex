import test from 'node:test';
import assert from 'node:assert/strict';
import { armNames, calledIn, problems } from './check-browser-commands.mjs';

const nothing = { folders: [], files: [] };
const call = (file, command, raw = false) => ({ file, command, raw });

test('reads match arms, on one line or several', () => {
	const rust = `
		"one" => {}
		"two" | "three" => {}
		"four"
		| "five" if own => {}
		"a_list", "entry",
		let x = "not_this";`;
	assert.deepEqual(armNames(rust), ['one', 'two', 'three', 'four', 'five']);
});

test('finds each way a page calls a command, and not a comment', () => {
	const called = calledIn(`
		// rpc.in_a_comment()
		void rpc
			.over_lines({ a });
		await callRpc<string | null>('by_name', {});
		await invoke<number[]>('raw_one');
		const c = IPC.by_constant;`);
	assert.deepEqual(
		[...called].sort(),
		[
			['by_constant', false],
			['by_name', false],
			['over_lines', false],
			['raw_one', true]
		].sort()
	);
});

test('fails on a command nothing serves, and on a raw call of one that is served', () => {
	const calls = [call('a.ts', 'served'), call('a.ts', 'missing'), call('b.ts', 'served', true)];
	assert.deepEqual(problems(calls, new Set(['served']), nothing).found, [
		'a.ts: missing (not served)',
		'b.ts: served (a raw invoke())'
	]);
});

test('a listed call passes, in its own file only', () => {
	const listed = { folders: [], files: [{ why: '', calls: { 'a.ts': ['missing'] } }] };
	const calls = [call('a.ts', 'missing'), call('b.ts', 'missing')];
	assert.deepEqual(problems(calls, new Set(), listed).found, ['b.ts: missing (not served)']);
});

test('a listing that is no longer true fails', () => {
	const listed = {
		folders: [{ why: '', paths: ['gone/'] }],
		files: [{ why: '', calls: { 'a.ts': ['served'] } }]
	};
	const { found } = problems([call('a.ts', 'served')], new Set(['served']), listed);
	assert.deepEqual(found, [
		'browser-commands.json: drop served of a.ts',
		'browser-commands.json: drop gone/'
	]);
});
