/**
 * What pictures and clips made on a paid service (OpenRouter) have cost,
 * summed since the user last reset the count in Settings → Image generation
 * or Settings → Video generation. Local and self-hosted backends cost
 * nothing and never land here.
 *
 * The count lives in core (`generation_spend`), so a picture or clip made
 * with the window closed, or from a browser, adds to the same total. This
 * module shows it and adds the window's own. It was kept in localStorage
 * before; that count is handed to core once and dropped here.
 */

import type { GenerationSpend } from '#lib/ipc/gen/GenerationSpend.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { errMessage } from '#lib/utils/error.ts';

export type { GenerationSpend };

/** Where the window kept the count before core did. */
const LEGACY_KEY = 'haruspex.generation.spend';

function fresh(): GenerationSpend {
	return { usd: 0, pictures: 0, clips: 0, unpriced: 0, since: new Date().toISOString() };
}

const count = (v: unknown): number =>
	typeof v === 'number' && Number.isFinite(v) && v >= 0 ? v : 0;

/** The count the window kept in localStorage, cleaned; `null` when there is none. */
function legacy(): GenerationSpend | null {
	let raw: unknown;
	try {
		raw = JSON.parse(localStorage.getItem(LEGACY_KEY) ?? 'null');
	} catch {
		return null;
	}
	if (!raw || typeof raw !== 'object') return null;
	const r = raw as Record<string, unknown>;
	return {
		usd: count(r.usd),
		pictures: Math.floor(count(r.pictures)),
		clips: Math.floor(count(r.clips)),
		unpriced: Math.floor(count(r.unpriced)),
		since: typeof r.since === 'string' ? r.since : new Date().toISOString()
	};
}

let spend = $state<GenerationSpend>(fresh());
/** The old count is on its way to core: a second load mustn't send it too. */
let handing = false;

/** Show what core answered; an answer with no count leaves the last one. */
function show(next: GenerationSpend | null | undefined): void {
	if (next && typeof next === 'object') spend = next;
}

function warn(what: string, e: unknown): void {
	console.warn(`[spend] could not ${what}: ${errMessage(e)}`);
}

/** The count, as last read from core. */
export function generationSpend(): GenerationSpend {
	return spend;
}

/**
 * Read the count from core, handing it the window's old count first if
 * there is one. Settings calls it when it shows the count.
 */
export async function loadGenerationSpend(): Promise<void> {
	try {
		const old = handing ? null : legacy();
		if (!old) {
			// Nothing to hand over, or a count too damaged to read.
			if (!handing) localStorage.removeItem(LEGACY_KEY);
			show(await rpc.generation_spend_get());
			return;
		}
		handing = true;
		try {
			show(await rpc.generation_spend_adopt({ spend: old }));
			localStorage.removeItem(LEGACY_KEY);
		} finally {
			handing = false;
		}
	} catch (e) {
		warn('read what generation has cost', e);
	}
}

/**
 * `made` pictures or clips that cost `usd` together, or that came with no
 * price (`null`).
 */
export function recordSpend(what: 'picture' | 'clip', made: number, usd: number | null): void {
	if (made <= 0) return;
	const priced = usd !== null && Number.isFinite(usd) && usd >= 0 ? usd : null;
	void rpc
		.generation_spend_record({ what, made, usd: priced })
		.then(show)
		.catch((e: unknown) => warn('count what generation cost', e));
}

export function resetGenerationSpend(): void {
	void rpc
		.generation_spend_reset()
		.then(show)
		.catch((e: unknown) => warn('reset the count', e));
}
