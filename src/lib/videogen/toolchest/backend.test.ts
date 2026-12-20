import { describe, it, expect, vi, beforeEach } from 'vitest';

const settings = vi.hoisted(() => ({
	videoModels: [
		{
			id: 'v1',
			name: 'ti2v',
			backend: 'llama-toolchest' as const,
			url: 'http://box:3000/',
			keyId: 'k1' as string | null,
			model: 'ti2v',
			options: {},
			caps: null,
			capsAt: null,
			renamed: false
		}
	]
}));
const entry = () => settings.videoModels[0];
const backend = () => videoBackendForEntry(entry())!;
const generateVideo = (...a: Parameters<VideoBackend['generate']>) => backend().generate(...a);
const resumeVideo = (...a: Parameters<VideoBackend['resume']>) => backend().resume(...a);
const probeVideo = () => backend().probe();
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings,
		apiKeys: { k1: 'sekrit' }
	})
);
vi.mock('#lib/stores/apiKeySecrets.ts', () => ({ apiKeysReady: () => Promise.resolve() }));
vi.mock('#lib/utils/async.ts', () => ({ sleep: () => Promise.resolve() }));

import compute2 from '#lib/toolchest/fixtures/models-compute2.json';
import vupscale from '#lib/toolchest/fixtures/models-vupscale.json';
import { invoke } from '@tauri-apps/api/core';
import {
	httpRouter,
	invokeArgs,
	invokeCalls,
	invokeRouter,
	type HttpAnswer,
	type HttpCall
} from '#lib/testing/invoke.ts';
import { parseGenerationModels } from '#lib/toolchest/models.ts';
import { readUpscaleJob, readVideoJob, videoProgressOf } from './backend.ts';
import { videoBackendForEntry } from '../index.ts';
import type { VideoBackend } from '../backend.ts';
import type { VideoJobHandle, VideoProgress, VideoRequest, VideoUpscaleRequest } from '../types.ts';

interface Call extends HttpCall {
	api_key: string;
}
type Answer = HttpAnswer<Call>;

/** What a `toolchest_*` command carries: the request, and an upload's form parts. */
interface Sent {
	call: Call & { body: Record<string, unknown> };
	fields?: boolean;
	files?: unknown[];
}

const HASH = 'c'.repeat(64);
const ID = 'a1b2c3d4e5f60718';
const JOB = `/v1/videos/jobs/${ID}`;

/** A video instance as `/v1/models` lists it, in `state`. */
function models(state = 'running') {
	return {
		object: 'list',
		data: [
			...compute2.data,
			{
				id: 'ti2v',
				object: 'model',
				owned_by: 'llama-toolchest',
				meta: {
					api: ['video.jobs', 'video.sync'],
					capabilities: ['text', 'start_image'],
					kind: 'video',
					model_set: 'wan22-ti2v-5b',
					recipe: 'wan22-ti2v-5b',
					state,
					video: {
						default_fps: 24,
						default_frames: 33,
						default_size: '832x480',
						max_frames: 121,
						max_size: '1280x704',
						measured_pixel_frames: 13178880
					}
				}
			}
		]
	};
}

const done = {
	id: ID,
	model: 'ti2v',
	status: 'succeeded',
	phase: '',
	queue_position: 0,
	progress: { pass: 1, step: 20, total_steps: 20 },
	video: {
		url: `${JOB}/video`,
		mime_type: 'video/webm',
		format: 'webm',
		frames: 33,
		fps: 24,
		width: 832,
		height: 480,
		bytes: 123456
	}
};

function jobRoutes(extra: Record<string, Answer> = {}): Record<string, Answer> {
	const states = [
		{ id: ID, status: 'queued', phase: 'queued', queue_position: 1 },
		{ id: ID, status: 'running', phase: 'starting' },
		{ id: ID, status: 'running', phase: 'generating', progress: { step: 5, total_steps: 20 } },
		done
	];
	let n = 0;
	return {
		'GET /v1/models': models(),
		'POST /v1/videos/jobs': states[0],
		[`GET ${JOB}`]: () => states[Math.min(++n, states.length - 1)],
		[`DELETE ${JOB}`]: null,
		...extra
	};
}

const SOUND_ONLY = { audio: [{ index: 1, codec: 'opus', channels: 2, sampleRate: 48000 }] };

function use(answers: Record<string, Answer>, probed: Record<string, unknown> = SOUND_ONLY) {
	vi.mocked(invoke)
		.mockReset()
		.mockImplementation(
			invokeRouter({
				comfy_cancel: null,
				audio_store_url: { hash: HASH, mime: 'video/webm', bytes: 123456 },
				video_probe_cached: probed,
				toolchest_json: httpRouter(answers),
				toolchest_upload: httpRouter(answers)
			})
		);
}

function calls(command: string) {
	return invokeCalls<Sent>(vi.mocked(invoke), command);
}

const request: VideoRequest = {
	title: 'Fox',
	prompt: 'a red fox in the snow',
	width: 832,
	height: 480,
	frames: 33,
	fps: 24,
	seed: 7
};

beforeEach(() => {
	entry().url = 'http://box:3000/';
	entry().keyId = 'k1';
	entry().model = 'ti2v';
	use(jobRoutes());
});

describe('reading video jobs', () => {
	it('reads a finished job and its file', () => {
		expect(readVideoJob(done)).toMatchObject({
			id: ID,
			status: 'succeeded',
			videoUrl: `${JOB}/video`,
			mime: 'video/webm',
			width: 832,
			height: 480,
			frames: 33,
			fps: 24
		});
		expect(readVideoJob({ status: 'queued' })).toBeNull();
	});

	it('turns the queue, start and steps into progress', () => {
		const job = (v: Record<string, unknown>) => readVideoJob({ id: ID, ...v })!;
		expect(videoProgressOf(job({ status: 'queued', queue_position: 2 }))).toEqual({
			phase: 'queued',
			ahead: 2
		});
		expect(videoProgressOf(job({ status: 'running', phase: 'starting' }))).toEqual({
			phase: 'starting'
		});
		expect(
			videoProgressOf(
				job({ status: 'running', phase: 'generating', progress: { step: 3, total_steps: 20 } })
			)
		).toEqual({ phase: 'generating', step: 3, totalSteps: 20 });
	});

	it('lists video instances with their limits', () => {
		const [ti2v] = parseGenerationModels(models(), 'video');
		expect(ti2v).toMatchObject({
			id: 'ti2v',
			capabilities: ['text', 'start_image'],
			video: {
				defaultFps: 24,
				defaultFrames: 33,
				defaultSize: '832x480',
				maxFrames: 121,
				maxSize: '1280x704',
				maxPixelFrames: 13178880
			}
		});
		expect(parseGenerationModels(models(), 'music')[0].video).toBeNull();
	});
});

describe('making a clip', () => {
	it('sends the job, follows it, keeps the clip for its chat and deletes it on the server', async () => {
		const seen: VideoProgress[] = [];
		const handles: VideoJobHandle[] = [];
		const result = await generateVideo(request, {
			conversationId: 'chat-1',
			onProgress: (p) => seen.push(p),
			onHandle: (h) => handles.push(h)
		});
		const [sent] = calls('toolchest_json').filter((a) => a.call.method === 'POST');
		expect(sent.call.body).toEqual({
			model: 'ti2v',
			prompt: 'a red fox in the snow',
			size: '832x480',
			frames: 33,
			fps: 24,
			seed: 7,
			output_format: 'webm'
		});
		expect(handles).toEqual([
			{
				backend: 'llama-toolchest',
				baseUrl: 'http://box:3000/',
				id: ID,
				model: 'ti2v',
				keyId: 'k1',
				entryId: 'v1'
			}
		]);
		expect(seen).toEqual([
			{ phase: 'queued', ahead: 1 },
			{ phase: 'starting' },
			{ phase: 'generating', step: 5, totalSteps: 20 },
			{ phase: 'saving' }
		]);
		expect(calls('audio_store_url')[0]).toEqual({
			url: `http://box:3000${JOB}/video`,
			apiKey: 'sekrit',
			mimeHint: 'video/webm',
			title: 'Fox',
			conversationId: 'chat-1',
			codeSessionId: null,
			credit: null
		});
		expect(invokeArgs<Sent>(vi.mocked(invoke), 'toolchest_json', -1).call).toMatchObject({
			method: 'DELETE',
			path: JOB
		});
		expect(result).toMatchObject({
			hash: HASH,
			width: 832,
			frames: 33,
			fps: 24,
			seed: 7,
			hasAudio: true
		});
		expect(calls('video_probe_cached')[0]).toMatchObject({ hash: HASH });
		expect(result.url).toBe(`haruspex-video://localhost/${HASH}`);
	});

	it('keeps a clip on the server as AVI, converted to WebM here', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				audio_store_url: { hash: HASH, mime: 'video/x-msvideo', bytes: 1 },
				video_cache_webm: { hash: 'd'.repeat(64), mime: 'video/webm', bytes: 1 },
				video_probe_cached: SOUND_ONLY,
				toolchest_json: httpRouter(
					jobRoutes({ [`GET ${JOB}`]: { ...done, video: { ...done.video, kept: true } } })
				)
			})
		);
		const result = await generateVideo({ ...request, keep: true });
		const [sent] = calls('toolchest_json').filter((a) => a.call.method === 'POST');
		expect(sent.call.body).toMatchObject({ keep_latent: true, output_format: 'avi' });
		expect(calls('video_cache_webm')[0]).toMatchObject({ hash: HASH, title: 'Fox' });
		expect(result).toMatchObject({ hash: 'd'.repeat(64), kept: true });
		expect(calls('toolchest_json').some((a) => a.call.method === 'DELETE')).toBe(false);
	});

	it('continues a kept clip, with no picture, and keeps only its new part', async () => {
		const segment = {
			...done,
			video: {
				...done.video,
				url: `${JOB}/video`,
				segment_url: `${JOB}/segment`,
				frames: 169,
				segment_frames: 72,
				kept: true
			}
		};
		use(jobRoutes({ [`GET ${JOB}`]: segment }));
		const result = await generateVideo({
			...request,
			frames: 97,
			startImage: { name: 'fox.png', hash: 'f'.repeat(64) },
			continueFrom: { jobId: 'src-job', overlapFrames: 25 }
		});
		expect(calls('toolchest_upload')).toHaveLength(0);
		const [sent] = calls('toolchest_json').filter((a) => a.call.method === 'POST');
		expect(sent.call.body).toMatchObject({
			continue_from: 'src-job',
			overlap_frames: 25,
			frames: 97,
			output_format: 'avi'
		});
		expect(sent.call.body.keep_latent).toBeUndefined();
		expect((calls('audio_store_url')[0] as unknown as { url: string }).url).toBe(
			`http://box:3000${JOB}/segment`
		);
		expect(result).toMatchObject({ continued: true, frames: 72 });
		expect(result.kept).toBeUndefined();
		// Not kept, so nothing continues it: deleted on the server.
		expect(calls('toolchest_json').some((a) => a.call.method === 'DELETE')).toBe(true);
	});

	it('reports the length the clip has, not the one asked for', async () => {
		// A clip that follows speech is as long as the speech: 0.72 s, not the 2.1 s that
		// 33 frames at 16 fps would be (#1317).
		use(jobRoutes(), {
			...SOUND_ONLY,
			durationSecs: 0.728,
			video: { codec: 'vp8', width: 832, height: 480, fpsNum: 16, fpsDen: 1, rotation: 0 }
		});
		const result = await generateVideo({ ...request, fps: 16 });
		expect(result).toMatchObject({ frames: 12, fps: 16, hasAudio: true });
	});

	it('sends a starting picture from the image cache as a form part', async () => {
		await generateVideo({ ...request, startImage: { name: 'fox.png', hash: 'f'.repeat(64) } });
		const [upload] = calls('toolchest_upload');
		expect(upload.files).toEqual([
			{
				field: 'start_image',
				filename: 'fox.png',
				hash: 'f'.repeat(64),
				cache: 'image',
				bytes: null
			}
		]);
		expect(upload.fields).toBe(true);
		expect(upload.call.body.prompt).toBe('a red fox in the snow');
	});

	it('sends an end picture as a second form part, alone or with a start', async () => {
		const end = { name: 'den.png', hash: 'e'.repeat(64) };
		await generateVideo({ ...request, endImage: end });
		expect(calls('toolchest_upload')[0].files).toEqual([
			{ field: 'end_image', filename: 'den.png', hash: end.hash, cache: 'image', bytes: null }
		]);
		await generateVideo({
			...request,
			startImage: { name: 'fox.png', hash: 'f'.repeat(64) },
			endImage: end
		});
		const both = calls('toolchest_upload')[1]!.files as { field: string }[];
		expect(both.map((f) => f.field)).toEqual(['start_image', 'end_image']);
	});

	it('sends to a stopped instance, which toolchest starts, but not a failed one', async () => {
		use(jobRoutes({ 'GET /v1/models': models('stopped') }));
		await generateVideo(request);
		expect(calls('toolchest_json').some((a) => a.call.method === 'POST')).toBe(true);
		use(jobRoutes({ 'GET /v1/models': models('failed') }));
		const before = calls('toolchest_json').filter((a) => a.call.method === 'POST').length;
		await expect(generateVideo(request)).rejects.toThrow(
			'ti2v is failed — check it in llama-toolchest.'
		);
		expect(calls('toolchest_json').filter((a) => a.call.method === 'POST').length).toBe(before);
	});

	it('cancels the job on the server', async () => {
		const controller = new AbortController();
		const routes = jobRoutes();
		const follow = routes[`GET ${JOB}`] as () => unknown;
		// Once stopped it reads as cancelled, so dropJob ends here rather than
		// asking after it into the next test (they run shuffled).
		routes[`GET ${JOB}`] = () =>
			controller.signal.aborted ? { id: ID, status: 'cancelled' } : follow();
		use(routes);
		await expect(
			generateVideo(request, {
				signal: controller.signal,
				onProgress: (p) => p.phase === 'starting' && controller.abort()
			})
		).rejects.toMatchObject({ kind: 'cancelled' });
		// Cancelled, then deleted once it has ended.
		await vi.waitFor(() =>
			expect(calls('toolchest_json').filter((a) => a.call.method === 'DELETE')).toHaveLength(2)
		);
	});

	it('says why a job failed', async () => {
		use(
			jobRoutes({
				[`GET ${JOB}`]: {
					id: ID,
					status: 'failed',
					error: 'the server restarted before the job finished'
				}
			})
		);
		await expect(generateVideo(request)).rejects.toThrow(
			/server restarted before the job finished/
		);
	});
});

describe('after a restart', () => {
	const handle: VideoJobHandle = {
		backend: 'llama-toolchest',
		baseUrl: 'http://box:3000/',
		id: ID,
		model: 'ti2v',
		keyId: 'k1'
	};

	it('follows the job on the server it went to, whatever the settings say now', async () => {
		entry().url = 'http://elsewhere:3000/';
		entry().keyId = null;
		const result = await resumeVideo(handle, request, { codeSessionId: 'code-1' });
		expect(calls('toolchest_json').some((a) => a.call.method === 'POST')).toBe(false);
		expect(calls('audio_store_url')[0]).toMatchObject({
			url: `http://box:3000${JOB}/video`,
			apiKey: 'sekrit',
			codeSessionId: 'code-1'
		});
		expect(result.model).toBe('ti2v');
	});

	it('passes on a 404 for a job the server no longer has', async () => {
		use({});
		await expect(resumeVideo(handle, request)).rejects.toMatchObject({ status: 404 });
	});
});

describe('probing', () => {
	it('says when the chosen instance is ready, or why not', async () => {
		expect(await probeVideo()).toMatchObject({ ok: true, detail: 'Connected — ti2v on box:3000.' });
		use(jobRoutes({ 'GET /v1/models': models('stopped') }));
		expect(await probeVideo()).toMatchObject({
			ok: true,
			detail: 'Connected — ti2v on box:3000 (stopped: it starts when used).'
		});
		use(jobRoutes({ 'GET /v1/models': models('failed') }));
		expect(await probeVideo()).toMatchObject({
			ok: false,
			detail: 'ti2v is failed — check it in llama-toolchest.'
		});
		entry().url = '';
		expect((await probeVideo()).ok).toBe(false);
	});
});

describe('one backend per video model', () => {
	const second = {
		id: 'v2',
		name: 'Other',
		backend: 'llama-toolchest' as const,
		url: 'http://other:3000',
		keyId: null,
		model: 'ti2v',
		options: {},
		caps: null,
		capsAt: null,
		renamed: false
	};

	it('reports caps, models and the entry name, each on its own server', async () => {
		use(jobRoutes());
		const { toolchestVideoFor } = await import('./backend.ts');
		const b = toolchestVideoFor(second);
		expect(await b.capabilities()).toMatchObject({
			text: true,
			startImage: true,
			endImage: false,
			sound: false,
			frameStep: 4,
			limits: { defaultSize: '832x480', maxFrames: 121 }
		});
		expect(await b.models!()).toContainEqual({ name: 'ti2v', label: 'ti2v' });
		expect(
			invokeCalls<{ call: { base_url: string } }>(vi.mocked(invoke), 'toolchest_json').every(
				(c) => c.call.base_url === 'http://other:3000'
			)
		).toBe(true);
		const result = await b.generate(request);
		expect(result.model).toBe('Other');
	});

	it("turns toolchest's errors into video backend errors", async () => {
		use({ 'GET /v1/models': models('failed') });
		const { toolchestVideoFor } = await import('./backend.ts');
		const { VideoBackendError } = await import('../backend.ts');
		const err = await toolchestVideoFor(second)
			.capabilities()
			.catch((e: unknown) => e);
		expect(err).toBeInstanceOf(VideoBackendError);
		expect(err).toMatchObject({ kind: 'unconfigured' });
	});
});

describe('upscaling a clip', () => {
	const UP = `/v1/videos/upscale/jobs/${ID}`;
	const withUpscalers = () => {
		const m = models();
		return { ...m, data: [...m.data, ...vupscale.data.filter((d) => d.meta.kind === 'vupscale')] };
	};
	const upDone = {
		id: ID,
		model: 'relayvsr-x2',
		status: 'succeeded',
		queue_position: 0,
		input: { format: 'avi', width: 832, height: 480, frames: 81, has_audio: true },
		audio_dropped: true,
		video: {
			url: `${UP}/video`,
			mime_type: 'video/webm',
			format: 'webm',
			frames: 81,
			width: 1664,
			height: 960,
			bytes: 999
		}
	};
	const upRequest: VideoUpscaleRequest = {
		title: 'Fox ×2',
		input: { hash: 'd'.repeat(64), width: 832, height: 480, frames: 81, fps: 16, hasAudio: true },
		upscaler: 'relayvsr-x2',
		scale: 2,
		seed: 3
	};

	function upscaleRoutes(): Record<string, Answer> {
		const states = [
			{ id: ID, status: 'queued', phase: 'queued', queue_position: 0 },
			{ id: ID, status: 'running', phase: 'upscaling', progress: { completed: 2, total: 6 } },
			upDone
		];
		let n = 0;
		return {
			'GET /v1/models': withUpscalers(),
			'POST /v1/videos/upscale/jobs': states[0],
			[`GET ${UP}`]: () => states[Math.min(++n, states.length - 1)],
			[`DELETE ${UP}`]: null
		};
	}

	it("says nothing of its server's upscalers: those are in Settings → Video generation → Upscalers", async () => {
		use(upscaleRoutes());
		expect(await backend().capabilities()).not.toHaveProperty('upscale');
	});

	it('sends the clip from the cache as a form, follows the job and keeps the result', async () => {
		use(upscaleRoutes());
		const seen: VideoProgress[] = [];
		const handles: VideoJobHandle[] = [];
		const made = await backend().upscale!(upRequest, {
			conversationId: 'chat-1',
			onProgress: (p) => seen.push(p),
			onHandle: (h) => handles.push(h)
		});
		const [sent] = calls('toolchest_upload');
		expect(sent.call.path).toBe('/v1/videos/upscale/jobs');
		expect(sent.call.body).toEqual({ model: 'relayvsr-x2', output_format: 'webm', seed: 3 });
		expect(sent.fields).toBe(true);
		expect(sent.files).toEqual([
			{ field: 'video', filename: 'clip.avi', hash: 'd'.repeat(64), cache: 'audio', bytes: null }
		]);
		expect(handles[0]).toMatchObject({ id: ID, model: 'relayvsr-x2', entryId: 'v1' });
		expect(seen).toContainEqual({ phase: 'generating', step: 2, totalSteps: 6 });
		expect(calls('audio_store_url')[0]).toMatchObject({ url: `http://box:3000${UP}/video` });
		expect(made).toMatchObject({
			width: 1664,
			height: 960,
			frames: 81,
			fps: 16,
			model: 'relayvsr-x2',
			hasAudio: false
		});
		expect(
			calls('toolchest_json').some((a) => a.call.method === 'DELETE' && a.call.path === UP)
		).toBe(true);
	});

	it('refuses an upscaler the server no longer has', async () => {
		use(upscaleRoutes());
		await expect(backend().upscale!({ ...upRequest, upscaler: 'gone' })).rejects.toThrow(
			/gone is not a video upscaler/
		);
	});

	it('follows an upscale job again after a restart', async () => {
		use(upscaleRoutes());
		const handle: VideoJobHandle = {
			backend: 'llama-toolchest',
			baseUrl: 'http://box:3000/',
			id: ID,
			model: 'relayvsr-x2',
			keyId: 'k1'
		};
		const made = await backend().resumeUpscale!(handle, upRequest);
		expect(made.width).toBe(1664);
		expect(calls('toolchest_upload')).toHaveLength(0);
	});

	it('reads windows done as steps', () => {
		expect(
			readUpscaleJob({ id: ID, status: 'running', progress: { completed: 1, total: 4 } })
		).toMatchObject({ step: 1, totalSteps: 4 });
	});

	it('draws an upscale over its passes, so the bar only goes up', () => {
		const at = (progress: Record<string, unknown>) =>
			readUpscaleJob({ id: ID, status: 'running', progress })?.step;
		// toolchest#903's field test: four windows, each stage counting again.
		const seen = [
			{ pass: 1, passes: 4, stage: 'loading', completed: 1133, total: 1133 },
			{ pass: 1, passes: 4, stage: 'video_upscale', completed: 1, total: 16 },
			{ pass: 1, passes: 4, stage: 'video_upscale', completed: 13, total: 16 },
			{ pass: 2, passes: 4, stage: 'preparing' },
			{ pass: 2, passes: 4, stage: 'video_upscale', completed: 13, total: 16 },
			{ pass: 3, passes: 4, stage: 'video_upscale', completed: 8, total: 16 },
			{ pass: 4, passes: 4, stage: 'video_upscale', completed: 1, total: 4 },
			{ pass: 4, passes: 4, stage: 'video_upscale', completed: 4, total: 4 }
		].map(at);
		expect(seen).toEqual([0, 16, 203, 250, 453, 625, 813, 1000]);
		expect(
			readUpscaleJob({ id: ID, status: 'running', progress: { pass: 1, passes: 4 } })
		).toMatchObject({ totalSteps: 1000 });
		// An older server numbers no pass, only how many there will be.
		expect(at({ passes: 3, stage: 'executing dgl' })).toBe(0);
	});
});
