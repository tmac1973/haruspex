import { parseDigestConfigFields } from '#lib/agent/jobs/types/_digestConfig.ts';

/** The email digest's settings, as the editor and the pipeline read them. */
export interface EmailDigestConfig {
	/** The email accounts to read (Settings → Integrations → Email ids). */
	accountIds: string[];
	/** What counts as important, in the user's words. */
	rule: string;
	/** How far back to look. */
	hours: number;
	/** At most this many messages on the card. */
	max: number;
}

export const DEFAULT_HOURS = 24;
export const DEFAULT_MAX = 8;

export function emailDigestDefaults(): EmailDigestConfig {
	return { accountIds: [], rule: '', hours: DEFAULT_HOURS, max: DEFAULT_MAX };
}

/** The config stored on a job; anything missing or malformed takes its default. */
export function parseEmailDigestConfig(typeConfig: string | null): EmailDigestConfig {
	const parsed = parseDigestConfigFields(
		typeConfig,
		{ hours: DEFAULT_HOURS, max: DEFAULT_MAX },
		'accountIds',
		'rule'
	);
	return {
		accountIds: parsed.list,
		rule: parsed.text,
		hours: parsed.hours,
		max: parsed.max
	};
}
