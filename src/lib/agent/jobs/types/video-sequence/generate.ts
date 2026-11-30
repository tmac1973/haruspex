/**
 * The Generate stage: the clip plan, one clip at a time, on the video
 * instance.
 *
 * A continuation carries on from the last second of the clip before it,
 * picture and sound, on a model that can (llama-toolchest's `continue`);
 * otherwise, or when the server refuses, it starts from that clip's true last
 * frame (a still taken from its file). A re-anchor ends on its section's
 * re-anchor still, and a transition runs from one section's last frame to
 * the picture the next one starts from. Each clip is saved into the episode
 * folder as soon as it is made, and the progress file says so, with the
 * server's job handle while one is in flight: a run that stopped carries on
 * from the next clip not made, and follows a job Haruspex closed on.
 */
import type {
	VideoGenerateOptions,
	VideoJobHandle,
	VideoProgress,
	VideoRequest,
	VideoResult,
	VideoStartImage
} from '#lib/videogen/types.ts';
import type {
	ClipPlan,
	EndRef,
	GenerateItem,
	PlanItem,
	StartRef
} from '#lib/sequence/spec/plan.ts';
import type { ClipProgress } from '#lib/sequence/spec/progress.ts';
import { fallbackFrames } from '#lib/sequence/spec/plan.ts';
import { continuationNegative, continuationPrompt } from '#lib/sequence/spec/continuePrompt.ts';
import { GENERATED_DIR } from '#lib/sequence/spec/paths.ts';
import { estimateRun } from '#lib/sequence/spec/estimate.ts';
import { firstFrameId, reanchorId } from '#lib/sequence/spec/progress.ts';
import { errMessage, isAbortError } from '#lib/utils/error.ts';
import { couldNotStart } from '#lib/toolchest/startFailure.ts';
import {
	degrade,
	release,
	sourceOf,
	type JoinMode,
	type RunState
} from '#lib/agent/jobs/types/video-sequence/continueClip.ts';

type ClipOpts = Pick<VideoGenerateOptions, 'onHandle' | 'onProgress'>;

/** What the stage reaches outside itself for. Paths are relative to the episode folder. */
export interface GenerateDeps {
	generate(req: VideoRequest, opts: ClipOpts): Promise<VideoResult>;
	/** Follow a job an earlier run sent; throws when the server no longer has it. */
	resume(handle: VideoJobHandle, req: VideoRequest, opts: ClipOpts): Promise<VideoResult>;
	/** A picture in the episode folder, put in the image cache for a request. */
	cacheImage(rel: string): Promise<VideoStartImage>;
	/** A sound in the episode folder, put in the audio cache for a speaking window. */
	cacheAudio(rel: string): Promise<{ name: string; hash: string }>;
	/** A frame of a clip as a PNG: its last, or the one at `atSecs`. */
	still(clip: string, out: string, at: 'first' | 'last' | number): Promise<void>;
	/** A finished clip, from the cache into the episode folder. */
	saveClip(hash: string, rel: string): Promise<void>;
	exists(rel: string): Promise<boolean>;
	/** Write the progress file as it is now. */
	saveProgress(): Promise<void>;
	/** Let go of a kept clip on the server once nothing will continue it. */
	release?(handle: VideoJobHandle): Promise<void>;
	/** Say where the stage is, for the step's output while it runs. */
	status(text: string): void;
	/**
	 * Attended: a section's first clip is made; go on, stop, or make it
	 * again (with a note for the prompt, which the caller writes into the spec).
	 */
	ask?(item: GenerateItem, made: VideoResult): Promise<'continue' | 'stop' | { redo: string }>;
	/**
	 * With a vision model: does the clip continue the picture it started
	 * from, and keep its section's look? Null when it could not tell.
	 */
	check?(
		item: GenerateItem,
		clip: string,
		against: { start: string | null; keyframe: string | null }
	): Promise<{ ok: boolean; problem?: string } | null>;
	seed(): number;
	now(): number;
	/** Wait, as when the server could not start the model; rejects when the run is cancelled. */
	pause(ms: number): Promise<void>;
	signal?: AbortSignal;
}

export interface GenerateRun {
	plan: ClipPlan;
	/** Each item's key, from `itemKeys`. */
	keys: Record<string, string>;
	/** The progress file's clips, updated as the stage goes. */
	clips: Record<string, ClipProgress>;
	/** Each still's file, by its progress id (`snow`, `snow-r6`, `phone-first`). */
	stills: Record<string, string>;
}

/** How the stage ended. */
export type GenerateOutcome =
	| { kind: 'done'; made: number; kept: number; secsPerClip: number | null }
	/** Attended: the user asked for a section's first clip again, with a note. */
	| { kind: 'redo'; section: string; note: string };

export const STILLS_DIR = '.haruspex/stills';

/** Where a generated clip goes in the episode folder. */
export function clipPath(id: string, mime = 'video/webm'): string {
	return `${GENERATED_DIR}/${id}.${mime === 'video/mp4' ? 'mp4' : 'webm'}`;
}

/** How many times a clip waits for a model the server could not start. */
export const START_WAITS = 3;
const START_WAIT_MS = 60_000;

/**
 * The order clips are made in: the plan's, except a transition that ends on
 * a generated clip's first frame waits until that clip is made.
 */
export function makeOrder(plan: ClipPlan): GenerateItem[] {
	const items = plan.items.filter((i): i is GenerateItem => i.kind === 'generate');
	const out: GenerateItem[] = [];
	const waiting = new Map<string, GenerateItem[]>();
	for (const item of items) {
		const end = item.end;
		const target =
			end?.kind === 'firstFrameOf' ? plan.items.find((i) => i.id === end.id) : undefined;
		if (target?.kind === 'generate' && !out.some((o) => o.id === target.id)) {
			waiting.set(target.id, [...(waiting.get(target.id) ?? []), item]);
			continue;
		}
		out.push(item);
		out.push(...(waiting.get(item.id) ?? []));
		waiting.delete(item.id);
	}
	return out;
}

function percent(p: VideoProgress): string {
	if (p.phase === 'queued') return p.ahead ? `queued, ${p.ahead} ahead` : 'queued';
	if (p.phase === 'starting') return 'starting the model';
	if (p.phase === 'saving') return 'saving';
	return p.totalSteps ? `${Math.round(((p.step ?? 0) / p.totalSteps) * 100)}%` : 'generating';
}

/** Turns a clip's start or end reference into a PNG in the episode folder. */
function pictures(run: GenerateRun, deps: GenerateDeps) {
	const byId = new Map<string, PlanItem>(run.plan.items.map((i) => [i.id, i]));
	const frameOf = async (id: string, which: 'first' | 'last'): Promise<string> => {
		const item = byId.get(id);
		const out = `${STILLS_DIR}/${id}-${which}.png`;
		if (item?.kind !== 'existing') {
			await deps.still(run.clips[id]?.file ?? clipPath(id), out, which);
			return out;
		}
		const taken = run.stills[firstFrameId(item.section)];
		if (which === 'first' && taken) return taken;
		const lastAt =
			item.out_secs !== undefined ? Math.max(0, item.out_secs - 1 / run.plan.fps) : 'last';
		await deps.still(item.path, out, which === 'first' ? (item.in_secs ?? 0) : lastAt);
		return out;
	};
	const pictureOf = async (ref: StartRef | EndRef | undefined): Promise<string | null> => {
		switch (ref?.kind) {
			case undefined:
			case 'text':
				return null;
			case 'keyframe':
			case 'portrait':
				return run.stills[ref.section] ?? null;
			case 'userImage':
				return ref.path;
			case 'reanchor':
				return run.stills[reanchorId(ref.section, ref.n)] ?? run.stills[ref.section] ?? null;
			case 'startOf':
				return pictureOf(ref.start);
			case 'lastFrameOf':
				return frameOf(ref.id, 'last');
			case 'firstFrameOf':
				return frameOf(ref.id, 'first');
		}
	};
	return pictureOf;
}

/** One clip to make: where it stands, and what to ask the server for. */
interface Job {
	item: GenerateItem;
	key: string;
	/** Where the stage is, for the status line. */
	where: string;
	/** The seed to start with. */
	seed: number;
	/** A job an earlier run left in flight on the server. */
	resume?: VideoJobHandle;
	/** Changed to `lastFrame` when the server refuses to continue. */
	mode: JoinMode;
	request: (seed: number) => VideoRequest;
	/** The picture it starts from, for the check. */
	start: string | null;
}

interface Made {
	result: VideoResult;
	seed: number;
	/** The server job that made it, which a kept clip is continued from. */
	handle: VideoJobHandle | null;
}

/**
 * Make one clip: follow its job if one is in flight, else make it, once more
 * on a new seed. A continuation the server refuses, or that fails twice, is
 * made from the last frame instead.
 */
async function makeClip(
	job: Job,
	run: GenerateRun,
	deps: GenerateDeps,
	state: RunState
): Promise<Made> {
	const { item, key, where } = job;
	// The server's job for the clip, as `onHandle` reports it.
	const sent: { handle: VideoJobHandle | null } = { handle: null };
	const opts = (seed: number): ClipOpts => ({
		onProgress: (p) => deps.status(`${where} — ${percent(p)}`),
		onHandle: (h) => {
			sent.handle = h;
			run.clips[item.id] = {
				key,
				status: 'running',
				handle: h,
				seed,
				...(job.mode === 'continue' ? { continued: true } : {})
			};
			void deps.saveProgress().catch((e) => console.warn('progress not saved', e));
		}
	});
	if (job.resume) {
		try {
			const result = await deps.resume(job.resume, job.request(job.seed), opts(job.seed));
			return { result, seed: job.seed, handle: job.resume };
		} catch (e) {
			if (isAbortError(e)) throw e;
			// The server no longer has it: make it again.
			run.clips[item.id] = { key, status: 'pending', seed: job.seed };
		}
	}
	let seed = job.seed;
	let waits = 0;
	for (let attempt = 0; ; attempt++) {
		try {
			sent.handle = null;
			const result = await deps.generate(job.request(seed), opts(seed));
			return { result, seed, handle: sent.handle };
		} catch (e) {
			if (isAbortError(e)) throw e;
			const why = errMessage(e);
			if (degrade(job, !!job.request(seed).keep, e, state, deps)) {
				attempt--;
				continue;
			}
			// The model couldn't load (another holds the GPU): a new seed won't
			// help. Wait and send the same request again, a few times.
			if (couldNotStart(why)) {
				if (waits >= START_WAITS) {
					run.clips[item.id] = { key, status: 'pending', seed };
					await deps.saveProgress();
					throw new Error(
						`The video server could not start the model for clip ${item.id} after ${START_WAITS + 1} tries: ${why}`,
						{ cause: e }
					);
				}
				waits++;
				attempt--;
				deps.status(`${where} — the server could not start the model; trying again in a minute`);
				await deps.pause(START_WAIT_MS);
				continue;
			}
			if (attempt >= 1 && job.mode === 'continue') {
				// Twice on the continuation: two more tries from the last frame.
				job.mode = 'lastFrame';
				deps.status(`${where} — continuing failed twice; starting from its last frame`);
				attempt = -1;
				seed = deps.seed();
				continue;
			}
			if (attempt >= 1) {
				run.clips[item.id] = { key, status: 'failed', seed };
				await deps.saveProgress();
				throw new Error(`Clip ${item.id} failed twice: ${why}`, { cause: e });
			}
			seed = deps.seed();
		}
	}
}

/**
 * Make a clip and keep it; with a check, a clip that fails is made once more
 * on a new seed and checked again. A second failure keeps the newer clip,
 * flagged: a long run never stalls on a judgement.
 */
async function makeChecked(job: Job, run: GenerateRun, deps: GenerateDeps, state: RunState) {
	const keyframe = job.item.join ? null : (run.stills[job.item.section] ?? null);
	const against = { start: job.start, keyframe: keyframe === job.start ? null : keyframe };
	let made = await makeClip(job, run, deps, state);
	let file = clipPath(job.item.id, made.result.mime);
	await deps.saveClip(made.result.hash, file);
	if (!deps.check) return { ...made, file, check: null };
	let check = await deps.check(job.item, file, against);
	if (check && !check.ok) {
		deps.status(`${job.where} — the check failed (${check.problem}); making it again`);
		// The one it replaces won't be continued.
		if (made.result.kept && made.handle) await deps.release?.(made.handle);
		// The same job, so a continuation the server refused stays a last-frame start.
		job.seed = deps.seed();
		job.resume = undefined;
		made = await makeClip(job, run, deps, state);
		file = clipPath(job.item.id, made.result.mime);
		await deps.saveClip(made.result.hash, file);
		check = await deps.check(job.item, file, against);
	}
	return { ...made, file, check: check ?? null };
}

/** The seed a clip starts with: a redo's new one, the one it had, the spec's, or a new one. */
function seedFor(
	item: GenerateItem,
	was: ClipProgress | undefined,
	fresh: boolean,
	redo: boolean,
	deps: GenerateDeps
): number {
	// A redo asked for gets a new seed, even where the spec names one.
	if (redo) return deps.seed();
	if (!fresh && was?.seed !== undefined) return was.seed;
	return item.seed ?? deps.seed();
}

/** Run the plan's clips; what was made, or a redo the user asked for. */
export async function runGenerate(run: GenerateRun, deps: GenerateDeps): Promise<GenerateOutcome> {
	const order = makeOrder(run.plan);
	const pictureOf = pictures(run, deps);
	const counts = { made: 0, kept: 0 };
	let secsPerClip: number | null = null;
	const reseed = new Set<string>();
	const state: RunState = { keepRefused: false };

	for (let k = 0; k < order.length; k++) {
		const item = order[k];
		if (deps.signal?.aborted) throw new DOMException('Aborted', 'AbortError');
		const key = run.keys[item.id];
		const was = run.clips[item.id];
		if (was?.status === 'done' && was.key === key && was.file && (await deps.exists(was.file))) {
			counts.kept++;
			continue;
		}
		const where = `clip ${k + 1} of ${order.length} — ${item.join ? `join ${item.join}` : `section ${item.section}`}`;
		deps.status(`${where} — preparing`);
		const job = await prepare(
			item,
			{ key, where, was, redo: reseed.has(item.id) },
			run,
			deps,
			pictureOf,
			state
		);
		const began = deps.now();
		const { result, seed, file, check, handle } = await makeChecked(job, run, deps, state);
		const secs = (deps.now() - began) / 1000;
		run.clips[item.id] = doneEntry(key, { result, seed, file, check, handle }, secs);
		// Its source is followed now: the server need not keep it.
		if (item.continues) await release(run, item.continues.id, deps);
		await deps.saveProgress();
		counts.made++;
		secsPerClip ??= secs;
		deps.status(progressLine(run, order, k, secsPerClip));
		const asked = await askAfter(item, result, deps);
		if (asked === 'again') {
			reseed.add(item.id);
			delete run.clips[item.id];
			counts.made--;
			k--;
		} else if (asked) {
			return asked;
		}
	}
	// Nothing more continues from what is still kept.
	for (const id of Object.keys(run.clips)) await release(run, id, deps);
	await deps.saveProgress();
	return { kind: 'done', ...counts, secsPerClip };
}

/** A clip's request, with its pictures cached once: a missing one is not the model failing. */
async function prepare(
	item: GenerateItem,
	at: { key: string; where: string; was: ClipProgress | undefined; redo: boolean },
	run: GenerateRun,
	deps: GenerateDeps,
	pictureOf: ReturnType<typeof pictures>,
	state: RunState
): Promise<Job> {
	const start = await pictureOf(item.start);
	const end = await pictureOf(item.end);
	const startImage = start ? await deps.cacheImage(start) : null;
	const endImage = end ? await deps.cacheImage(end) : null;
	// A speaking window: its speech, and the speaking instance's size and rate.
	const audio = item.audio ? await deps.cacheAudio(item.audio.out) : null;
	const size = audio && run.plan.speakingSize ? run.plan.speakingSize : run.plan;
	const fresh = at.redo || at.was?.key !== at.key;
	const inFlight = !fresh && at.was?.status === 'running' ? at.was.handle : undefined;
	const source = sourceOf(item, run, state);
	// A job in flight is followed as it was sent.
	const mode: JoinMode = (inFlight ? at.was?.continued : source) ? 'continue' : 'lastFrame';
	const job: Job = {
		item,
		key: at.key,
		where: at.where,
		seed: seedFor(item, at.was, fresh, at.redo, deps),
		start,
		mode,
		...(inFlight ? { resume: inFlight } : {}),
		request: (seed) => {
			const common = {
				title: item.id,
				...(item.negative_prompt ? { negativePrompt: item.negative_prompt } : {}),
				width: size.width,
				height: size.height,
				fps: item.fps ?? run.plan.fps,
				seed,
				...(item.keep && !state.keepRefused ? { keep: true } : {})
			};
			if (job.mode === 'continue' && item.continues) {
				const negative = continuationNegative(item.prompt, item.negative_prompt);
				return {
					...common,
					...(negative ? { negativePrompt: negative } : {}),
					prompt: continuationPrompt(item.prompt, source?.held ?? { kind: 'unknown' }),
					frames: item.frames,
					continueFrom: { jobId: source?.jobId ?? '', overlapFrames: item.continues.overlapFrames }
				};
			}
			return {
				...common,
				prompt: item.prompt,
				frames: fallbackFrames(item),
				...(startImage ? { startImage } : {}),
				...(endImage ? { endImage } : {}),
				...(audio ? { audio, followAudio: true } : {})
			};
		}
	};
	return job;
}

/** A made clip's progress: where it is, how it was made, and whether the server keeps it. */
function doneEntry(
	key: string,
	made: Made & { file: string; check: ClipProgress['check'] | null },
	secs: number
): ClipProgress {
	const { result, handle, check } = made;
	return {
		key,
		status: 'done',
		file: made.file,
		seed: result.seed ?? made.seed,
		hasAudio: result.hasAudio,
		secs,
		...(check ? { check } : {}),
		...(result.continued ? { continued: true } : {}),
		...(result.kept && handle ? { kept: handle } : {}),
		...(result.held ? { held: result.held } : {})
	};
}

function progressLine(run: GenerateRun, order: GenerateItem[], k: number, secs: number): string {
	const left = estimateRun({ ...run.plan, items: order.slice(k + 1) }, secs);
	const time = left.minutes !== null && left.clips ? ` About ${left.minutes} min left.` : '';
	return `${k + 1} of ${order.length} clips made.${time}`;
}

/** Attended, after a section's first clip: null to go on, 'again' for a new seed, or a redo. */
async function askAfter(
	item: GenerateItem,
	result: VideoResult,
	deps: GenerateDeps
): Promise<null | 'again' | GenerateOutcome> {
	if (!deps.ask || !item.id.endsWith('-01') || item.join) return null;
	const answer = await deps.ask(item, result);
	if (answer === 'stop') throw new DOMException('Aborted', 'AbortError');
	if (answer === 'continue') return null;
	const note = answer.redo.trim();
	return note ? { kind: 'redo', section: item.section, note } : 'again';
}
