import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import { PERSONAL_KEYS, personalPart } from './personalKeys';

describe('personal settings keys', () => {
	it('are the keys core keeps for each user (settings/personal.rs)', () => {
		const source = readFileSync(
			resolve(process.cwd(), 'src-tauri/crates/haruspex-core/src/settings/personal.rs'),
			'utf8'
		);
		const start = source.indexOf('pub const PERSONAL_KEYS');
		const body = source.slice(start, source.indexOf('];', start));
		const rust = [...body.matchAll(/"([A-Za-z0-9_]+)"/g)].map((m) => m[1]);
		expect(rust.length).toBeGreaterThan(20);
		expect([...PERSONAL_KEYS].sort()).toEqual(rust.sort());
	});

	it("keep only a section's personal keys", () => {
		expect(personalPart({ theme: 'dark', leanMode: true })).toEqual({ theme: 'dark' });
	});
});
