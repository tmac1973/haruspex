/**
 * A llama-toolchest server's video instances (Wan 2.2, LTX-2.3 and the like):
 * one backend per video model in Settings → Video generation.
 *
 * A clip is a job on toolchest's queue (`/v1/videos/jobs`): polled once a
 * second for its phase and step (`followJob`), then downloaded straight into
 * the audio cache by Rust (`audio_store_url`) and deleted from the server.
 * Cancelling sends `DELETE`. The job's id is reported (`onHandle`) as soon as
 * it is queued, so `resume` can follow it again after a restart.
 *
 * A starting or ending picture goes as a file part from the image cache, so
 * it never crosses the bridge. A finished clip is probed for a sound track,
 * since toolchest's meta doesn't say which sets make one.
 */

import { invoke } from '@tauri-apps/api/core';
import type { StoredAudio } from '#lib/ipc/gen/StoredAudio.ts';
import { videoOverrides } from '#lib/video/binaries.ts';
import type { ToolchestInstance } from '#lib/toolchest/models.ts';
import {
	ToolchestError,
	toolchestJson,
	toolchestUpload,
	type ToolchestConfig
} from '#lib/toolchest/client.ts';
import { hostOf } from '#lib/utils/http.ts';
import { followJob, removeJob, type JobLike } from '#lib/toolchest/jobs.ts';
import {
	instanceLabel,
	MODELS_ROUTE,
	settleJob,
	storeJobFile,
	toolchestServer,
	usable
} from '#lib/toolchest/kind.ts';
import { entryConfigKey } from '#lib/generation/entry.ts';
import { videoSrc } from '#lib/videogen/url.ts';
import { whatWasMade } from '#lib/videogen/clip.ts';
import { capsFromInstance } from '#lib/videogen/capsOf.ts';
import { VideoBackendError, type VideoBackend } from '#lib/videogen/backend.ts';
import { registerVideoBackendKind } from '#lib/videogen/registry.ts';
import type {
	VideoGenerateOptions,
	VideoModelEntry,
	VideoProgress,
	VideoRequest,
	VideoResult,
	VideoUpscaleRequest
} from '#lib/videogen/types.ts';

export const ROUTES = {
	models: MODELS_ROUTE,
	jobs: '/v1/videos/jobs',
	job: (id: string) => `/v1/videos/jobs/${encodeURIComponent(id)}`,
	upscaleJobs: '/v1/videos/upscale/jobs',
	upscaleJob: (id: string) => `/v1/videos/upscale/jobs/${encodeURIComponent(id)}`
} as const;

/** A video job, as Haruspex reads it. */
export interface VideoJob extends JobLike {
	phase: string;
	ahead: number;
	step: number;
	totalSteps: number;
	model: string;
	/** Where the finished file is, on the server: `/v1/videos/jobs/<id>/video`. */
	videoUrl: string | null;
	mime: string;
	width: number;
	height: number;
	frames: number;
	fps: number;
	/** A continuation's new part alone: `/v1/videos/jobs/<id>/segment`. */
	segmentUrl: string | null;
	segmentFrames: number;
	/** The server kept the latent, so the job can be continued. */
	kept: boolean;
	error: string | null;
}

type Json = Record<string, unknown>;
const obj = (v: unknown): Json => (v && typeof v === 'object' ? (v as Json) : {});
const text = (v: unknown) => (typeof v === 'string' ? v : '');
const int = (v: unknown) => (typeof v === 'number' && Number.isFinite(v) ? v : 0);
const STATUSES: JobLike['status'][] = ['queued', 'running', 'succeeded', 'failed', 'cancelled'];

export function readVideoJob(v: unknown): VideoJob | null {
	const j = obj(v);
	if (typeof j.id !== 'string' || !j.id) return null;
	const progress = obj(j.progress);
	const video = obj(j.video);
	const url = text(video.url);
	const segment = text(video.segment_url);
	const error = obj(j.error);
	return {
		id: j.id,
		status: STATUSES.includes(j.status as JobLike['status'])
			? (j.status as JobLike['status'])
			: 'queued',
		phase: text(j.phase),
		ahead: int(j.queue_position),
		step: int(progress.step),
		totalSteps: int(progress.total_steps),
		model: text(j.model),
		videoUrl: url.startsWith('/') ? url : null,
		mime: text(video.mime_type) || 'video/webm',
		width: int(video.width),
		height: int(video.height),
		frames: int(video.frames),
		fps: int(video.fps),
		segmentUrl: segment.startsWith('/') ? segment : null,
		segmentFrames: int(video.segment_frames),
		kept: video.kept === true,
		error: text(j.error) || text(error.message) || null
	};
}

/** Thousandths of the whole job, when the server numbers its passes. */
export const UPSCALE_STEPS = 1000;

/**
 * A video upscale job, read into the same shape; its video has no frame rate.
 * Its progress is over the whole job when the server says which of `passes`
 * windows it is on (`pass`), with the `video_upscale` stage's `completed` of
 * `total` for the part of the pass done: those counts start again at every
 * stage and every pass, so on their own they run to 100% more than once. A
 * server that sends no pass gives its counts as they are.
 */
export function readUpscaleJob(v: unknown): VideoJob | null {
	const j = obj(v);
	const job = readVideoJob(v);
	if (!job) return null;
	const progress = obj(j.progress);
	const completed = int(progress.completed);
	const total = int(progress.total);
	const pass = int(progress.pass);
	const passes = int(progress.passes);
	if (pass < 1 || passes < 1) return { ...job, step: completed, totalSteps: total };
	const upscaling = /upscale/i.test(text(progress.stage)) && total > 0;
	const part = upscaling ? Math.min(completed / total, 1) : 0;
	const done = (Math.min(pass, passes) - 1 + part) / passes;
	return { ...job, step: Math.round(done * UPSCALE_STEPS), totalSteps: UPSCALE_STEPS };
}

export function videoProgressOf(job: VideoJob): VideoProgress {
	if (job.status === 'queued' || job.phase === 'queued') {
		return { phase: 'queued', ...(job.ahead > 0 ? { ahead: job.ahead } : {}) };
	}
	if (job.phase === 'starting') return { phase: 'starting' };
	if (job.phase === 'saving') return { phase: 'saving' };
	return {
		phase: 'generating',
		...(job.totalSteps > 0 ? { step: job.step, totalSteps: job.totalSteps } : {})
	};
}

/**
 * The job request: JSON, or a form's text fields when a picture goes with it.
 * A kept clip and a continuation come only as AVI: DGL writes sound into
 * nothing else.
 */
export function buildVideoBody(req: VideoRequest, model: string): Json {
	const chained = !!(req.keep || req.continueFrom);
	const body: Json = {
		model,
		prompt: req.prompt.trim(),
		size: `${req.width}x${req.height}`,
		fps: req.fps,
		seed: req.seed,
		output_format: chained ? 'avi' : 'webm'
	};
	if (req.continueFrom) {
		body.continue_from = req.continueFrom.jobId;
		body.overlap_frames = req.continueFrom.overlapFrames;
	} else if (req.keep) {
		body.keep_latent = true;
	}
	// With speech and no length asked for, the server follows the speech.
	if (!(req.audio && req.followAudio)) body.frames = req.frames;
	if (req.negativePrompt?.trim()) body.negative_prompt = req.negativePrompt.trim();
	return body;
}

/** The pictures (from the image cache) and speech (from the audio cache) a request sends as form parts. */
export function videoFiles(req: VideoRequest) {
	const files = [];
	// A continuation starts from its source's last second, and takes no picture.
	const pictures = req.continueFrom
		? []
		: ([
				['start_image', req.startImage],
				['end_image', req.endImage]
			] as const);
	for (const [field, image] of pictures) {
		if (image) {
			files.push({
				field,
				filename: image.name,
				hash: image.hash,
				cache: 'image' as const,
				bytes: null
			});
		}
	}
	if (req.audio) {
		files.push({
			field: 'audio',
			filename: req.audio.name,
			hash: req.audio.hash,
			cache: 'audio' as const,
			bytes: null
		});
	}
	return files;
}

/** Follow a job to its end and keep the clip; `model` is what the answer names. */
async function finish(
	cfg: ToolchestConfig,
	created: VideoJob,
	model: string,
	req: VideoRequest,
	opts: VideoGenerateOptions
): Promise<VideoResult> {
	const job = settleJob(
		await followJob(cfg, created, ROUTES.job, readVideoJob, {
			signal: opts.signal,
			onJob: (j) => opts.onProgress?.(videoProgressOf(j))
		})
	);
	// A continuation's `video.url` is the whole video so far; its new part is the segment.
	const path = req.continueFrom ? job.segmentUrl : job.videoUrl;
	if (!path) throw new ToolchestError('rejected', 'llama-toolchest gave no video.');
	opts.onProgress?.({ phase: 'saving' });
	const keep = {
		title: req.title,
		conversationId: opts.conversationId,
		codeSessionId: opts.codeSessionId
	};
	let stored = await storeJobFile(cfg, path, job.mime, keep);
	if (stored.mime === AVI) stored = await asWebm(stored.hash, keep);
	// A kept clip stays on the server until the clip that continues it is made.
	if (!req.keep) removeJob(cfg, ROUTES.job(job.id));
	// A clip that follows speech is as long as the speech, not `req.frames` (#1317).
	const made = await whatWasMade(stored.hash, {
		width: job.width || req.width,
		height: job.height || req.height,
		frames: (req.continueFrom ? job.segmentFrames : job.frames) || req.frames,
		fps: job.fps || req.fps
	});
	return {
		hash: stored.hash,
		url: videoSrc(stored.hash) ?? '',
		mime: stored.mime,
		...made,
		seed: req.seed,
		model,
		...(req.keep && job.kept ? { kept: true } : {}),
		...(req.continueFrom ? { continued: true } : {})
	};
}

const AVI = 'video/x-msvideo';

/** An AVI from the cache as WebM, which the webview plays. */
function asWebm(
	hash: string,
	keep: { title?: string; conversationId?: string; codeSessionId?: string }
): Promise<StoredAudio> {
	return invoke<StoredAudio>('video_cache_webm', {
		hash,
		title: keep.title || null,
		conversationId: keep.conversationId ?? null,
		codeSessionId: keep.codeSessionId ?? null,
		overrides: videoOverrides()
	});
}

/** The upscale job's text fields. */
export function buildUpscaleBody(req: VideoUpscaleRequest): Json {
	return { model: req.upscaler, output_format: 'webm', seed: req.seed };
}

/** Follow an upscale job to its end and keep the clip. */
async function finishUpscale(
	cfg: ToolchestConfig,
	created: VideoJob,
	req: VideoUpscaleRequest,
	opts: VideoGenerateOptions
): Promise<VideoResult> {
	const job = settleJob(
		await followJob(cfg, created, ROUTES.upscaleJob, readUpscaleJob, {
			signal: opts.signal,
			onJob: (j) => opts.onProgress?.(videoProgressOf(j))
		})
	);
	if (!job.videoUrl) throw new ToolchestError('rejected', 'llama-toolchest gave no video.');
	opts.onProgress?.({ phase: 'saving' });
	const stored = await storeJobFile(cfg, job.videoUrl, job.mime, {
		title: req.title,
		conversationId: opts.conversationId,
		codeSessionId: opts.codeSessionId
	});
	removeJob(cfg, ROUTES.upscaleJob(job.id));
	return {
		hash: stored.hash,
		url: videoSrc(stored.hash) ?? '',
		mime: stored.mime,
		width: job.width || req.input.width * req.scale,
		height: job.height || req.input.height * req.scale,
		frames: job.frames || req.input.frames,
		fps: req.input.fps,
		seed: req.seed,
		model: req.upscaler,
		hasAudio: false
	};
}

type Server = ReturnType<typeof toolchestServer>;

/** A clip may be up to 512 MiB; give its upload ten minutes. */
const UPLOAD_MS = 600_000;

/** Each entry's view of its server, kept while the entry's config is unchanged. */
const servers = new Map<string, { key: string; server: Server }>();

function serverFor(entry: VideoModelEntry): Server {
	const key = entryConfigKey(entry);
	const have = servers.get(entry.id);
	if (have?.key === key) return have.server;
	const server = toolchestServer('video', () => ({
		baseUrl: entry.url,
		keyId: entry.keyId,
		modelId: entry.model
	}));
	servers.set(entry.id, { key, server });
	return server;
}

/** Send `req` to its upscaler on `server` and follow the job to its end. */
async function upscaleOn(
	server: Server,
	req: VideoUpscaleRequest,
	opts: VideoGenerateOptions
): Promise<VideoResult> {
	const cfg = await server.config();
	// Fresh, since an upscaler may have been added or stopped since the last read.
	await server.instances(cfg, opts.signal);
	if (!server.upscalers().some((i) => i.id === req.upscaler)) {
		throw new ToolchestError(
			'unconfigured',
			`${req.upscaler} is not a video upscaler on ${hostOf(cfg.baseUrl)} any more.`
		);
	}
	const file = {
		field: 'video',
		filename: 'clip.avi',
		hash: req.input.hash,
		cache: 'audio' as const,
		bytes: null
	};
	const created = readUpscaleJob(
		await toolchestUpload(
			cfg,
			{ path: ROUTES.upscaleJobs, body: buildUpscaleBody(req), timeoutMs: UPLOAD_MS },
			[file],
			opts.signal,
			true
		)
	);
	if (!created) throw new ToolchestError('rejected', 'llama-toolchest made no job.');
	opts.onHandle?.({
		backend: 'llama-toolchest',
		baseUrl: cfg.baseUrl,
		id: created.id,
		model: req.upscaler,
		keyId: server.keyId()
	});
	return finishUpscale(cfg, created, req, opts);
}

/** Toolchest's error as a video backend's, so routing knows which ones to pass over. */
function asVideoError(e: unknown): unknown {
	if (!(e instanceof ToolchestError)) return e;
	return new VideoBackendError(e.kind, e.message, { status: e.status, code: e.code });
}

async function mapped<T>(run: () => Promise<T>): Promise<T> {
	try {
		return await run();
	} catch (e) {
		throw asVideoError(e);
	}
}

/** The backend for one toolchest video model. */
export function toolchestVideoFor(entry: VideoModelEntry): VideoBackend {
	const server = serverFor(entry);

	async function ready(signal?: AbortSignal): Promise<ToolchestInstance> {
		const instance = await server.readyInstance(await server.config(), signal);
		if (!instance.video) {
			throw new ToolchestError('unconfigured', `${instance.id} is not a video model.`);
		}
		return instance;
	}

	return {
		kind: 'llama-toolchest',
		probe: () => mapped(() => server.probe()),
		capabilities: (signal) => mapped(async () => capsFromInstance(await ready(signal))!),
		upscale: (req, opts = {}) => mapped(() => upscaleOn(server, req, opts)),
		resumeUpscale: (handle, req, opts = {}) =>
			mapped(async () => {
				const cfg = await server.configFor(handle.baseUrl, handle.keyId);
				return finishUpscale(cfg, readUpscaleJob({ id: handle.id })!, req, opts);
			}),
		models: (signal) =>
			mapped(async () =>
				(await server.instances(await server.config(), signal))
					.filter(usable)
					.map((i) => ({ name: i.id, label: instanceLabel(i) }))
			),
		generate: (req, opts = {}) =>
			mapped(async () => {
				const cfg = await server.config();
				const instance = await ready(opts.signal);
				const body = buildVideoBody(req, instance.id);
				const files = videoFiles(req);
				if (req.audio && !instance.capabilities.includes('audio')) {
					throw new ToolchestError('unconfigured', `${instance.id} can't make someone speak.`);
				}
				const created = readVideoJob(
					files.length > 0
						? await toolchestUpload(cfg, { path: ROUTES.jobs, body }, files, opts.signal, true)
						: await toolchestJson(cfg, { method: 'POST', path: ROUTES.jobs, body }, opts.signal)
				);
				if (!created) throw new ToolchestError('rejected', 'llama-toolchest made no job.');
				opts.onHandle?.({
					backend: 'llama-toolchest',
					baseUrl: cfg.baseUrl,
					id: created.id,
					model: instance.id,
					keyId: server.keyId()
				});
				return finish(cfg, created, entry.name, req, opts);
			}),
		release: async (handle) => {
			try {
				const cfg = await server.configFor(handle.baseUrl, handle.keyId);
				removeJob(cfg, ROUTES.job(handle.id));
			} catch (e) {
				console.warn('kept clip not released', e);
			}
		},
		resume: (handle, req, opts = {}) =>
			mapped(async () => {
				const cfg = await server.configFor(handle.baseUrl, handle.keyId);
				const name =
					handle.entryId === entry.id && handle.model === entry.model ? entry.name : handle.model;
				return finish(cfg, readVideoJob({ id: handle.id })!, name, req, opts);
			})
	};
}

registerVideoBackendKind('llama-toolchest', toolchestVideoFor);

/** The video instances on `entry`'s server, as its last probe or generation saw them. */
export function seenToolchestVideoInstances(entry: VideoModelEntry): ToolchestInstance[] {
	return serverFor(entry).seen();
}
