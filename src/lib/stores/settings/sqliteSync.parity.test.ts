import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import { sectionForKey } from '#lib/stores/settings/sqliteSync.ts';

function extractRustSectionMap(source: string): Map<string, string> {
	const fnStart = source.indexOf('pub fn section_for_app_key');
	const fnEnd = source.indexOf('pub fn is_desktop_only_setting_key', fnStart);
	const body = source.slice(fnStart, fnEnd);

	const map = new Map<string, string>();
	const armRe = /((?:"[A-Za-z0-9_]+"(?:\s*\|\s*)?)+)\s*=>\s*SettingsSection::([A-Za-z]+)/g;
	for (const match of body.matchAll(armRe)) {
		const section = match[2].toLowerCase();
		for (const keyMatch of match[1].matchAll(/"([A-Za-z0-9_]+)"/g)) {
			map.set(keyMatch[1], section);
		}
	}
	return map;
}

describe('settings key-to-section parity (TS sqliteSync.ts <-> Rust sections.rs)', () => {
	it('maps every key in Rust section_for_app_key to the exact same section in TS', () => {
		const rustPath = resolve(
			process.cwd(),
			'src-tauri/crates/haruspex-core/src/settings/sections.rs'
		);
		const rustSource = readFileSync(rustPath, 'utf8');
		const rustMap = extractRustSectionMap(rustSource);

		expect(rustMap.size).toBeGreaterThan(70);
		for (const [key, rustSection] of rustMap.entries()) {
			expect(sectionForKey(key), `key "${key}" section mismatch`).toBe(rustSection);
		}
	});
});
