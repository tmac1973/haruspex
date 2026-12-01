import { errMessage } from '#lib/utils/error.ts';

export type SpecEntriesResult =
	{ ok: true; obj: Record<string, unknown>; entries: unknown[] } | { ok: false; errors: string[] };

/**
 * Shared JSON preamble for declarative spec files (`assets/spec/parse.ts`,
 * `models3d/spec/parse.ts`): validates that the input is valid JSON, a plain
 * object, and contains an `"entries"` array.
 */
export function parseSpecEntries(json: string): SpecEntriesResult {
	let raw: unknown;
	try {
		raw = JSON.parse(json);
	} catch (e) {
		return { ok: false, errors: [`The spec is not valid JSON — ${errMessage(e)}`] };
	}
	if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
		return { ok: false, errors: ['The spec must be a JSON object.'] };
	}
	const obj = raw as Record<string, unknown>;
	if (!Array.isArray(obj.entries)) {
		return { ok: false, errors: ['The spec has no "entries" array.'] };
	}
	return { ok: true, obj, entries: obj.entries };
}
