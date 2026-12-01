/**
 * Shared tolerant JSON config parser for digest job types (email-digest,
 * news-digest): a list of strings, a free-text rule/interest string, a
 * lookback window in hours, and a maximum item count.
 */

export interface DigestConfigFields {
	list: string[];
	text: string;
	hours: number;
	max: number;
}

export function parseDigestConfigFields(
	typeConfig: string | null,
	defaults: { hours: number; max: number },
	listKey: string,
	textKey: string
): DigestConfigFields {
	const out: DigestConfigFields = {
		list: [],
		text: '',
		hours: defaults.hours,
		max: defaults.max
	};
	if (!typeConfig) return out;
	try {
		const raw = JSON.parse(typeConfig) as Record<string, unknown>;
		const rawList = raw[listKey];
		if (Array.isArray(rawList)) {
			out.list = rawList.filter((item): item is string => typeof item === 'string');
		}
		const rawText = raw[textKey];
		if (typeof rawText === 'string') out.text = rawText;
		if (typeof raw.hours === 'number' && raw.hours > 0) out.hours = raw.hours;
		if (typeof raw.max === 'number' && raw.max > 0) out.max = raw.max;
	} catch {
		// A config that doesn't parse runs on the defaults, and the editor shows them.
	}
	return out;
}
