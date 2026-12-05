/**
 * The structured result of a Home card's job (`haruspex-core` writes it), and
 * the parsing of a model's JSON reply.
 */
import { errMessage } from '#lib/utils/error.ts';

/** One item of a card result's `{ items: [...] }`. */
export interface ResultSchema {
	/** The field holding the item's id, checked against the candidates. */
	idField: string;
	/** The other fields the model writes, by type. */
	fields: Record<string, 'string' | 'number'>;
	/** At most this many items are kept. */
	max: number;
}

/** The first JSON object in a model's reply, code fences and prose around it allowed. */
export function parseModelJson(text: string): unknown {
	const unfenced = text.replace(/```(?:json)?/gi, '');
	const start = unfenced.indexOf('{');
	if (start < 0) throw new Error('The reply has no JSON object.');
	// Find the object's closing brace, skipping braces inside strings.
	let depth = 0;
	let inString = false;
	for (let i = start; i < unfenced.length; i++) {
		const c = unfenced[i];
		if (inString) {
			if (c === '\\') i++;
			else if (c === '"') inString = false;
		} else if (c === '"') inString = true;
		else if (c === '{') depth++;
		else if (c === '}' && --depth === 0) {
			try {
				return JSON.parse(unfenced.slice(start, i + 1));
			} catch (e) {
				throw new Error(`The JSON doesn't parse: ${errMessage(e)}`, { cause: e });
			}
		}
	}
	throw new Error('The JSON object is not closed.');
}
