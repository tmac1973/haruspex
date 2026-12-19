/**
 * A llama-toolchest server's ACE-Step instances as the music backend.
 *
 * A song is a job on toolchest's queue (`/v1/music/jobs`): polled once a
 * second for its phase, then downloaded straight into the audio cache by
 * Rust (`audio_store_url`), because toolchest forgets it after a day, and
 * then deleted from the server, except on a model that retakes songs (ACE
 * Music): there the job stays for the day toolchest keeps it, and the song
 * keeps its id (`audio_job`), so a retake can start from it. Cancelling the turn sends `DELETE`, which
 * ace-server honours mid-song. The job's id is reported (`onHandle`), so
 * `resume` can follow it again after a restart.
 * Instances are started in toolchest; a stopped one is a sentence here.
 * One backend per music model in Settings → Music generation.
 */

import { registerMusicBackendKind } from '#lib/music/registry.ts';
import type { MusicBackend, ProbeResult } from '#lib/music/backend.ts';
import {
	MusicBackendError,
	type MusicGenerateOptions,
	type MusicJobHandle,
	type MusicCaps,
	type MusicModelEntry,
	type MusicRequest,
	type MusicResult
} from '#lib/music/types.ts';
import { NO_SONGS, knownTasks, takesSongs, uploadsOf, writesScores } from '#lib/music/tasks.ts';
import {
	ToolchestError,
	toolchestJson,
	toolchestUpload,
	type ToolchestConfig
} from '#lib/toolchest/client.ts';
import { followJob, removeJob } from '#lib/toolchest/jobs.ts';
import { settleJob, storeJobFile, toolchestServer } from '#lib/toolchest/kind.ts';
import type { ToolchestInstance } from '#lib/toolchest/models.ts';
import { entryConfigKey } from '#lib/generation/entry.ts';
import { audioSrc } from '#lib/audio/url.ts';
import type { AudioCredit } from '#lib/ipc/gen/AudioCredit.ts';
import {
	ROUTES,
	buildJobBody,
	mimeFor,
	musicProgressOf,
	readMusicJob,
	type MusicJob
} from '#lib/music/toolchest/adapter.ts';

type Server = ReturnType<typeof toolchestServer>;

/** Each entry's view of its server, kept while the entry's config is unchanged. */
const servers = new Map<string, { key: string; server: Server }>();

function serverFor(entry: MusicModelEntry): Server {
	const key = entryConfigKey(entry);
	const have = servers.get(entry.id);
	if (have?.key === key) return have.server;
	const server = toolchestServer('music', () => ({
		baseUrl: entry.url,
		keyId: entry.keyId,
		modelId: entry.model
	}));
	servers.set(entry.id, { key, server });
	return server;
}

/** The music instances on `entry`'s server, as its last probe or song saw them. */
export function seenMusicInstances(entry: MusicModelEntry): ToolchestInstance[] {
	return serverFor(entry).seen();
}

/** What an instance can do, as toolchest lists it. */
export function capsOfInstance(i: ToolchestInstance): MusicCaps {
	const m = i.music;
	return {
		tasks: knownTasks(i.tasks),
		uploads: takesSongs(i.tasks, m?.uploads ?? null),
		...(writesScores(i.tasks, m?.score ?? null) ? { score: true } : {}),
		...(m?.maxSeconds ? { maxSeconds: m.maxSeconds } : {}),
		...(m?.maxRequestBytes ? { maxRequestBytes: m.maxRequestBytes } : {}),
		...(i.attribution ? { credit: i.attribution } : {})
	};
}

/** Refuse a score cover the instance can't take, or one too large for it, before it queues. */
function checkScore(instance: ToolchestInstance, body: Record<string, unknown>): void {
	if (!writesScores(instance.tasks, instance.music?.score ?? null)) {
		throw new MusicBackendError('rejected', `${instance.id} can't follow a score.`);
	}
	const most = instance.music?.maxRequestBytes;
	const size = [body.caption, body.lyrics, body.score]
		.map((v) => (typeof v === 'string' ? new TextEncoder().encode(v).length : 0))
		.reduce((a, b) => a + b, 0);
	if (most && size > most) {
		throw new MusicBackendError(
			'rejected',
			`The score, lyrics and caption come to ${size} bytes; ${instance.id} takes at most ${most}. Shorten the score or the lyrics.`
		);
	}
}

function asMusicError(e: unknown): unknown {
	if (!(e instanceof ToolchestError)) return e;
	if (e.kind === 'cancelled') return new MusicBackendError('cancelled', 'Cancelled.');
	return new MusicBackendError(e.kind, e.message, { status: e.status });
}

async function run(
	server: Server,
	cfg: ToolchestConfig,
	req: MusicRequest,
	opts: MusicGenerateOptions
): Promise<MusicResult> {
	const instance = await server.readyInstance(cfg, opts.signal);
	const body = buildJobBody(req, instance.id);
	const files = uploadsOf(req);
	if (files.length && !takesSongs(instance.tasks, instance.music?.uploads ?? null)) {
		throw new MusicBackendError('rejected', NO_SONGS);
	}
	if (req.score) checkScore(instance, body);
	const created = readMusicJob(
		files.length
			? await toolchestUpload(cfg, { path: ROUTES.jobs, body }, files, opts.signal)
			: await toolchestJson(cfg, { method: 'POST', path: ROUTES.jobs, body }, opts.signal)
	);
	if (!created) throw new MusicBackendError('rejected', 'llama-toolchest made no job.');
	const credit = instance.attribution ?? null;
	const retakes = instance.tasks.includes('retake');
	opts.onHandle?.({
		backend: 'llama-toolchest',
		baseUrl: cfg.baseUrl,
		id: created.id,
		model: instance.id,
		extra: {
			keyId: server.keyId(),
			...(credit ? { creditText: credit.text, creditUrl: credit.url } : {}),
			...(retakes ? { retakes: '1' } : {})
		}
	});
	return finish(cfg, created, instance.id, req, opts, { credit, retakes });
}

/**
 * Follow a job to its end and keep the song. A model that `retakes` keeps
 * the job, and the song its id; any other's job is deleted.
 */
async function finish(
	cfg: ToolchestConfig,
	created: MusicJob,
	model: string,
	req: MusicRequest,
	opts: MusicGenerateOptions,
	kept: { credit: AudioCredit | null; retakes: boolean }
): Promise<MusicResult> {
	const job = settleJob(
		await followJob(cfg, created, ROUTES.job, readMusicJob, {
			signal: opts.signal,
			onJob: (j) => opts.onProgress?.(musicProgressOf(j))
		})
	);
	if (!job.audioUrl) throw new MusicBackendError('rejected', 'llama-toolchest gave no audio.');
	opts.onProgress?.({ phase: 'saving' });
	const stored = await storeJobFile(cfg, job.audioUrl, mimeFor(req.format), {
		title: req.title,
		conversationId: opts.conversationId,
		codeSessionId: opts.codeSessionId,
		credit: kept.credit,
		scorePath: job.scoreUrl,
		job: kept.retakes ? { model, id: job.id } : null
	});
	if (!kept.retakes) removeJob(cfg, ROUTES.job(job.id));
	return {
		hash: stored.hash,
		url: audioSrc(stored.hash) ?? '',
		mime: stored.mime,
		durationSec: job.result.duration ?? req.durationSec,
		seed: job.result.seed ?? req.seed,
		model,
		bpm: job.result.bpm,
		key: job.result.keyscale
	};
}

/** The credit a job handle carries, as `run` saved it. */
function creditOf(handle: MusicJobHandle): AudioCredit | null {
	const text = handle.extra?.creditText;
	const url = handle.extra?.creditUrl;
	return text && url ? { text, url } : null;
}

/** The backend for one music model on a llama-toolchest server. */
export function toolchestMusicFor(entry: MusicModelEntry): MusicBackend {
	const server = serverFor(entry);
	return {
		kind: 'llama-toolchest',

		probe(): Promise<ProbeResult> {
			return server.probe();
		},

		async capabilities(signal?: AbortSignal): Promise<MusicCaps> {
			const cfg = await server.config();
			try {
				return capsOfInstance(await server.readyInstance(cfg, signal));
			} catch (e) {
				throw asMusicError(e);
			}
		},

		async generate(req: MusicRequest, opts: MusicGenerateOptions = {}): Promise<MusicResult> {
			const cfg = await server.config();
			try {
				return await run(server, cfg, req, opts);
			} catch (e) {
				throw asMusicError(e);
			}
		},

		resume: (handle, req, opts = {}) => resume(server, handle, req, opts)
	};
}

/** Follow a job a handle names, on the server it went to. */
async function resume(
	server: Server,
	handle: MusicJobHandle,
	req: MusicRequest,
	opts: MusicGenerateOptions
): Promise<MusicResult> {
	// The server it went to, whatever Settings → Music generation says now.
	const cfg = await server.configFor(handle.baseUrl, handle.extra?.keyId);
	try {
		const job = readMusicJob({ id: handle.id })!;
		return await finish(cfg, job, handle.model, req, opts, {
			credit: creditOf(handle),
			retakes: handle.extra?.retakes === '1'
		});
	} catch (e) {
		throw asMusicError(e);
	}
}

registerMusicBackendKind('llama-toolchest', toolchestMusicFor);
