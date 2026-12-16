import assert from 'node:assert/strict';
import test from 'node:test';
import { analyzeRustGraph, stripTestAndComments } from './check-rust-cycles.mjs';

test('passes on an acyclic graph with db using only allowed leaf utilities', () => {
	const res = analyzeRustGraph({
		'time_util.rs': 'pub fn now_ms() -> i64 { 0 }',
		'db/mod.rs': 'use crate::time_util::now_ms;',
		'server/mod.rs': 'use crate::db::Db;'
	});
	assert.deepEqual(res.sccs, []);
	assert.deepEqual(res.dbViolations, []);
});

test('detects a 2-module cycle', () => {
	const res = analyzeRustGraph({
		'hardware.rs': 'use crate::models::ModelInfo;',
		'models.rs': 'use crate::hardware::HardwareInfo;'
	});
	assert.deepEqual(res.sccs, [['hardware', 'models']]);
});

test('detects a forbidden db -> domain upward import', () => {
	const res = analyzeRustGraph({
		'db/commands.rs': 'use crate::server::ServerManager;',
		'server/mod.rs': 'pub struct ServerManager;'
	});
	assert.equal(res.dbViolations.length, 1);
	assert.equal(res.dbViolations[0].target, 'server');
	assert.deepEqual(res.dbViolations[0].files, ['db/commands.rs']);
});

test('ignores #[cfg(all(test, …))] blocks too', () => {
	const src = `
		pub fn ok() {}
		#[cfg(all(test, windows))]
		mod windows_tests {
			use crate::host_tools::command::OsCommandHost;
		}
		pub fn kept() { use crate::shell::Kept; }
	`;
	const out = stripTestAndComments(src);
	assert.equal(out.includes('OsCommandHost'), false);
	assert.equal(out.includes('Kept'), true);
	assert.equal(
		stripTestAndComments('#[cfg(all(unix, test))] mod t { use crate::x::Y; }').includes('Y'),
		true
	);
});

test('ignores #[cfg(test)] blocks and comments', () => {
	const src = `
		// use crate::server::Fake;
		/* use crate::models::Fake; */
		pub fn ok() { let _ = "crate::owner::Fake"; }
		#[cfg(test)]
		mod tests {
			use crate::server::ServerManager;
		}
	`;
	assert.equal(stripTestAndComments(src).includes('ServerManager'), false);
	const res = analyzeRustGraph({
		'db/mod.rs': src,
		'server/mod.rs': 'use crate::db::ok;'
	});
	assert.deepEqual(res.sccs, []);
	assert.deepEqual(res.dbViolations, []);
});
