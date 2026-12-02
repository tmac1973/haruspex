/**
 * Check every model in a Settings list against its server at once: which
 * still answer, which the server no longer has, and which could not be
 * checked. A server that is down says nothing about its models, so only a
 * server that answered with its list can call a model gone.
 */

import { errMessage } from '#lib/utils/error.ts';

/** What a backend's probe says, as far as a check needs it. */
export interface ProbeLike {
	ok: boolean;
	detail: string;
	/** The server's models; absent when the server did not answer. */
	models?: readonly { name: string }[];
}

/** `ok`: it answered. `gone`: its server answered without it. `problem`: anything else. */
export type CheckOutcome = 'ok' | 'gone' | 'problem';

export interface EntryCheck {
	outcome: CheckOutcome;
	/** The probe's own words, for a tooltip. */
	detail: string;
}

/** What `probe` says about an entry whose model is `model`. */
export function checkOutcome(model: string, probe: ProbeLike): CheckOutcome {
	if (probe.ok) return 'ok';
	const id = model.trim();
	if (id && probe.models && !probe.models.some((m) => m.name === id)) return 'gone';
	return 'problem';
}

interface Checkable {
	id: string;
	backend: string;
	url: string;
	keyId: string | null;
	model: string;
}

/**
 * Probe each of `entries`, one at a time per server and servers side by
 * side, so a server with many models is not asked for its list all at once.
 * `onResult` is told each answer as it comes.
 */
export async function checkEntries<E extends Checkable>(
	entries: readonly E[],
	probe: (e: E) => Promise<ProbeLike>,
	onResult: (e: E, check: EntryCheck) => void
): Promise<void> {
	const byServer = new Map<string, E[]>();
	for (const e of entries) {
		const key = JSON.stringify([e.backend, e.url.trim(), e.keyId]);
		byServer.set(key, [...(byServer.get(key) ?? []), e]);
	}
	await Promise.all(
		[...byServer.values()].map(async (group) => {
			for (const e of group) {
				let check: EntryCheck;
				try {
					const r = await probe(e);
					check = { outcome: checkOutcome(e.model, r), detail: r.detail };
				} catch (err) {
					check = { outcome: 'problem', detail: errMessage(err) };
				}
				onResult(e, check);
			}
		})
	);
}
