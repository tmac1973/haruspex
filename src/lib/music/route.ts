/**
 * Which saved music model makes a song: the one the call names, or else the
 * first, in the user's order, that can do what the request needs (the task,
 * and a song sent with it). A model that doesn't answer is passed over for
 * the next; one known to be unable is never asked.
 *
 * Capabilities come from what each entry keeps; the one chosen is probed
 * before it runs, and what it says then is kept. As `#lib/videogen/route.ts`.
 */

import { musicBackendForEntry } from '#lib/music/index.ts';
import { musicEntries, musicEntryByName, saveMusicCaps } from '#lib/music/entries.ts';
import type { MusicBackend } from '#lib/music/backend.ts';
import {
	MusicBackendError,
	type MusicCaps,
	type MusicModelEntry,
	type MusicRequest,
	type MusicTask
} from '#lib/music/types.ts';
import { DEFAULT_MAX_SECONDS } from '#lib/music/tasks.ts';
import { hostOf } from '#lib/toolchest/client.ts';
import { couldNotStart } from '#lib/toolchest/startFailure.ts';
import { errMessage } from '#lib/utils/error.ts';

/** What a request asks of a music model. */
export interface MusicNeed {
	task: MusicTask;
	/** A song goes with it: a source to work on, or a style reference. */
	uploads: boolean;
	/**
	 * How long a new song is to be. A model that makes one that long is
	 * preferred, but one that can't still takes it, made as long as it can
	 * (`fitLength`).
	 */
	seconds?: number;
	/** It follows an ABC score (a `cover` with no source song). */
	score?: boolean;
}

export const NOT_SET_UP =
	'Music generation is not set up. The user can add a music model in Settings → Music generation.';

const SECTION = 'Settings → Music generation';

/** What `req` needs. */
export function needOf(
	req: Pick<MusicRequest, 'task' | 'source' | 'reference' | 'score'> & { durationSec?: number }
): MusicNeed {
	const task = req.task ?? 'text2music';
	const fresh = task === 'text2music' || !!req.score;
	return {
		task,
		uploads: !!(req.source || req.reference),
		...(fresh && req.durationSec ? { seconds: req.durationSec } : {}),
		...(req.score ? { score: true } : {})
	};
}

/** The longest new song `caps` says its model makes. */
export function maxSecondsOf(caps: MusicCaps): number {
	return caps.maxSeconds ?? DEFAULT_MAX_SECONDS;
}

function longEnough(caps: MusicCaps, need: MusicNeed): boolean {
	return !need.seconds || need.seconds <= maxSecondsOf(caps);
}

/**
 * Shorten `req` to the longest song the routed model makes; the note that
 * says so, or null when it fits.
 */
export function fitLength(req: { durationSec: number }, routed: RoutedMusic): string | null {
	const most = maxSecondsOf(routed.caps);
	if (req.durationSec <= most) return null;
	req.durationSec = most;
	return `Length set to ${most} s, the longest ${routed.entry.name} makes.`;
}

/** How a sentence says a model can't run each task. */
const TASK_PHRASE: Record<MusicTask, string> = {
	text2music: 'make a new song',
	cover: 'restyle a song',
	repaint: 'redo or extend a song',
	lego: 'add an instrument',
	extract: 'pull out an instrument',
	complete: 'complete instruments',
	retake: 'retake a song'
};

/** What `caps` can't do of `need`, as phrases; none when it can do it all. */
export function cantDo(caps: MusicCaps, need: MusicNeed): string[] {
	const missing: string[] = [];
	if (!caps.tasks.includes(need.task)) missing.push(TASK_PHRASE[need.task]);
	if (need.uploads && !caps.uploads) missing.push('take a song to work from');
	if (need.score && !caps.score) missing.push('follow a score');
	return missing;
}

export function meetsNeed(caps: MusicCaps, need: MusicNeed): boolean {
	return cantDo(caps, need).length === 0;
}

/** `e` and its server, for a sentence that lists several. */
function place(e: MusicModelEntry): string {
	return e.url.trim() ? `${e.name} (${hostOf(e.url)})` : e.name;
}

function cant(missing: string[]): string {
	return `can't ${missing.join(' or ')}`;
}

/** The hint for a stem task no model runs: what it takes. */
function stemHint(need: MusicNeed): string {
	return need.task === 'lego' || need.task === 'extract' || need.task === 'complete'
		? ' It needs a base model, such as ACE-Step 1.5 XL base.'
		: '';
}

/** Why every model in `known` can't do `need`: the one thing none can, else that none does it all. */
function noneCanSay(need: MusicNeed, known: { entry: MusicModelEntry; caps: MusicCaps }[]): string {
	const each = known.map((k) => cantDo(k.caps, need));
	const asked = [...new Set(each.flat())];
	const nobody = asked.filter((m) => each.every((list) => list.includes(m)));
	if (nobody.length > 0) {
		return `None of the music models in ${SECTION} can ${nobody[0]}.${stemHint(need)}`;
	}
	return `None of the music models in ${SECTION} can do all of that: ${known
		.map((k, i) => `${k.entry.name} ${cant(each[i])}`)
		.join('; ')}.`;
}

/**
 * An error that means "try the next model": the server is away, the model
 * isn't there, or the server couldn't start it. Only the unnamed path asks:
 * a model the chat model named still fails as itself.
 */
export function passOver(e: unknown): boolean {
	if (!(e instanceof MusicBackendError)) return false;
	if (e.kind === 'unreachable' || e.kind === 'unconfigured') return true;
	return e.kind === 'rejected' && couldNotStart(e.message);
}

/** A model that answered and can't do the job. */
class CannotDo extends Error {
	constructor(
		readonly caps: MusicCaps,
		readonly missing: string[]
	) {
		super('cannot do it');
	}
}

/** `entry`'s backend, probed and asked what it can do (kept), or why not. */
export async function readyMusicEntry(
	entry: MusicModelEntry,
	signal?: AbortSignal
): Promise<{ backend: MusicBackend; caps: MusicCaps }> {
	const backend = musicBackendForEntry(entry);
	if (!backend) {
		throw new MusicBackendError('unconfigured', `${entry.name} is not a kind this build can use.`);
	}
	const probed = await backend.probe(signal);
	if (!probed.ok) throw new MusicBackendError('unreachable', probed.detail);
	const caps = await backend.capabilities(signal);
	saveMusicCaps(entry.id, caps);
	return { backend, caps };
}

export interface RoutedMusic {
	entry: MusicModelEntry;
	backend: MusicBackend;
	caps: MusicCaps;
}

/**
 * The entries worth asking, in order: those known to be able (those long
 * enough first), then those no probe has answered for.
 */
function candidates(need: MusicNeed): MusicModelEntry[] {
	const list = musicEntries();
	const able = list.filter((e) => e.caps && meetsNeed(e.caps, need));
	able.sort((a, b) => Number(longEnough(b.caps!, need)) - Number(longEnough(a.caps!, need)));
	const unknown = list.filter((e) => !e.caps);
	return [...able, ...unknown];
}

/** The model `name` names, ready and able, or why not (naming those that can). */
async function routeNamed(
	name: string,
	need: MusicNeed,
	signal?: AbortSignal
): Promise<RoutedMusic> {
	const entry = musicEntryByName(name);
	if (!entry) {
		const names = musicEntries().map((e) => e.name);
		throw new MusicBackendError(
			'rejected',
			`There is no music model called ${name}. The models are: ${names.join(', ')}.`
		);
	}
	const ready = await readyMusicEntry(entry, signal);
	const missing = cantDo(ready.caps, need);
	if (missing.length > 0) {
		const others = musicEntries()
			.filter((e) => e.id !== entry.id && e.caps && meetsNeed(e.caps, need))
			.map((e) => e.name);
		const can = others.length ? ` ${others.join(', ')} can.` : '';
		throw new MusicBackendError('rejected', `${entry.name} ${cant(missing)}.${can}`);
	}
	return { entry, ...ready };
}

/** Add the models known to be unable, which were never asked: they still say why. */
function addKnownUnable(
	need: MusicNeed,
	unable: { entry: MusicModelEntry; caps: MusicCaps }[],
	reasons: { entry: MusicModelEntry; reason: string }[]
): void {
	for (const entry of musicEntries()) {
		if (
			entry.caps &&
			!meetsNeed(entry.caps, need) &&
			!reasons.some((r) => r.entry.id === entry.id)
		) {
			unable.push({ entry, caps: entry.caps });
			reasons.push({ entry, reason: cant(cantDo(entry.caps, need)) });
		}
	}
}

/**
 * The model that makes a song needing `need`: `named`, or the first that can.
 * Throws the not-set-up sentence for an empty list, what's missing when every
 * model answered and none can, or each model's reason otherwise.
 */
export async function routeMusic(
	need: MusicNeed,
	opts: { named?: string; signal?: AbortSignal } = {}
): Promise<RoutedMusic> {
	if (musicEntries().length === 0) throw new MusicBackendError('unconfigured', NOT_SET_UP);
	if (opts.named) return routeNamed(opts.named, need, opts.signal);
	const reasons: { entry: MusicModelEntry; reason: string }[] = [];
	const unable: { entry: MusicModelEntry; caps: MusicCaps }[] = [];
	// One that can, but not that long: taken when none longer can.
	let short: RoutedMusic | null = null;
	for (const entry of candidates(need)) {
		try {
			const ready = await readyMusicEntry(entry, opts.signal);
			const missing = cantDo(ready.caps, need);
			if (missing.length > 0) throw new CannotDo(ready.caps, missing);
			if (longEnough(ready.caps, need)) return { entry, ...ready };
			short ??= { entry, ...ready };
		} catch (e) {
			if (e instanceof CannotDo) {
				unable.push({ entry, caps: e.caps });
				reasons.push({ entry, reason: cant(e.missing) });
				continue;
			}
			if (!passOver(e)) throw e;
			reasons.push({ entry, reason: errMessage(e).replace(/\.$/, '') });
		}
	}
	if (short) return short;
	addKnownUnable(need, unable, reasons);
	if (unable.length === musicEntries().length) {
		throw new MusicBackendError('rejected', noneCanSay(need, unable));
	}
	throw new MusicBackendError(
		'unreachable',
		`No music model could make it: ${reasons.map((r) => `${place(r.entry)}: ${r.reason}`).join('; ')}.`
	);
}

/**
 * Why no music model can do `need`, or null when one can or can't be asked
 * now. While no model is known to be able, those no probe has answered for
 * are asked first, so a tool refuses before it reads a song or starts a task.
 */
export async function refusalFor(need: MusicNeed, signal?: AbortSignal): Promise<string | null> {
	const list = musicEntries();
	if (list.length === 0) return NOT_SET_UP;
	const known: { entry: MusicModelEntry; caps: MusicCaps }[] = [];
	let unknown = false;
	for (const entry of list) {
		let caps = entry.caps;
		if (!caps) {
			try {
				caps = (await readyMusicEntry(entry, signal)).caps;
			} catch {
				// Unreachable now: the run says so if no other model can.
				unknown = true;
				continue;
			}
		}
		if (meetsNeed(caps, need)) return null;
		known.push({ entry, caps });
	}
	return unknown ? null : noneCanSay(need, known);
}
