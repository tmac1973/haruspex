import { describe, it, expect, vi, beforeEach } from 'vitest';

/** The music model's server, key and instance, as its entry in Settings keeps them. */
const at = vi.hoisted(() => ({
	url: 'http://box:3000/',
	keyId: 'k1' as string | null,
	model: 'ace-gpu2'
}));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: {},
		apiKeys: { k1: 'sekrit' }
	})
);
vi.mock('#lib/stores/apiKeySecrets.ts', () => ({ apiKeysReady: () => Promise.resolve() }));
vi.mock('#lib/utils/async.ts', () => ({ sleep: () => Promise.resolve() }));

import compute2 from '#lib/toolchest/fixtures/models-compute2.json';
import asmodean from '#lib/toolchest/fixtures/models-asmodean.json';
import succeeded from './fixtures/job-succeeded.json';
import refused from './fixtures/refused-not-running.json';
import { toolchestMusicFor } from './backend';
import { musicModel } from '#lib/testing/musicModels.ts';
import { invoke } from '@tauri-apps/api/core';
import {
	httpCalls,
	httpRouter,
	invokeArgs,
	invokeRouter,
	type HttpAnswer,
	type HttpCall
} from '#lib/testing/invoke.ts';
import {
	MusicBackendError,
	type MusicJobHandle,
	type MusicProgress,
	type MusicRequest
} from '#lib/music/types.ts';

/** A recorded `/v1/models` with its ACE instance in `state`. */
function musicState(fixture: typeof compute2, state: string) {
	const models = structuredClone(fixture);
	for (const m of models.data) if (m.meta?.kind === 'music') m.meta.state = state;
	return models;
}

interface Call extends HttpCall {
	api_key: string;
}
type Answer = HttpAnswer<Call>;

/** The backend for the entry `at` describes now. */
const backend = () =>
	toolchestMusicFor(
		musicModel('llama-toolchest', { url: at.url, keyId: at.keyId, model: at.model })
	);

const HASH = 'c'.repeat(64);
const JOB = '/v1/music/jobs/3f9a1c0d7e2b4a61';

function use(answers: Record<string, Answer>) {
	vi.mocked(invoke)
		.mockReset()
		.mockImplementation(
			invokeRouter({
				comfy_cancel: null,
				audio_store_url: { hash: HASH, mime: 'audio/mpeg', bytes: 1024 },
				toolchest_json: httpRouter(answers),
				toolchest_upload: httpRouter(answers)
			})
		);
}

function jobRoutes(extra: Record<string, Answer> = {}): Record<string, Answer> {
	const states = [
		{ id: '3f9a1c0d7e2b4a61', status: 'queued', phase: 'queued', queue_position: 2 },
		{ id: '3f9a1c0d7e2b4a61', status: 'running', phase: 'composing' },
		{ id: '3f9a1c0d7e2b4a61', status: 'running', phase: 'synthesizing' },
		succeeded
	];
	let n = 0;
	return {
		'GET /v1/models': musicState(compute2, 'running'),
		'POST /v1/music/jobs': states[0],
		[`GET ${JOB}`]: () => states[Math.min(++n, states.length - 1)],
		...extra
	};
}

const request: MusicRequest = {
	title: 'Rain',
	caption: 'lo-fi, rain',
	instrumental: true,
	durationSec: 45,
	seed: 1234,
	format: 'mp3'
};

describe('llama-toolchest music backend', () => {
	beforeEach(() => {
		at.url = 'http://box:3000/';
		at.keyId = 'k1';
		at.model = 'ace-gpu2';
		use(jobRoutes());
	});

	it('makes a song through a job and keeps it in the audio cache', async () => {
		const seen: MusicProgress[] = [];
		const result = await backend().generate(request, {
			conversationId: 'chat-1',
			onProgress: (p) => seen.push(p)
		});
		expect(seen).toEqual([
			{ phase: 'queued', ahead: 2 },
			{ phase: 'composing' },
			{ phase: 'synthesizing' },
			{ phase: 'saving' }
		]);
		expect(result).toMatchObject({
			hash: HASH,
			mime: 'audio/mpeg',
			durationSec: 45,
			bpm: 82,
			key: 'D minor',
			model: 'ace-gpu2'
		});
		expect(result.url).toContain(HASH);
		const stored = invokeArgs(vi.mocked(invoke), 'audio_store_url');
		expect(stored).toEqual({
			url: `http://box:3000${JOB}/audio`,
			apiKey: 'sekrit',
			mimeHint: 'audio/mpeg',
			title: 'Rain',
			conversationId: 'chat-1',
			codeSessionId: null,
			credit: null
		});
		// Kept in the audio cache, so the server can let go of it.
		const last = httpCalls(vi.mocked(invoke), 'toolchest_json').at(-1)!;
		expect(`${last.method} ${last.path}`).toBe(`DELETE ${JOB}`);
	});

	it('cancels the job on the server when the turn is cancelled', async () => {
		const controller = new AbortController();
		use(
			jobRoutes({
				[`GET ${JOB}`]: () => {
					// Once stopped it reads as cancelled, so dropJob ends here rather
					// than asking after it into the next test (they run shuffled).
					if (controller.signal.aborted) return { id: '3f9a1c0d7e2b4a61', status: 'cancelled' };
					controller.abort();
					return { id: '3f9a1c0d7e2b4a61', status: 'running', phase: 'composing' };
				},
				[`DELETE ${JOB}`]: null
			})
		);
		await expect(backend().generate(request, { signal: controller.signal })).rejects.toMatchObject({
			kind: 'cancelled'
		});
		const paths = httpCalls(vi.mocked(invoke), 'toolchest_json').map(
			(c) => `${c.method} ${c.path}`
		);
		expect(paths).toContain(`DELETE ${JOB}`);
	});

	it('queues on a stopped instance, which toolchest starts, but says a failed one is', async () => {
		use(jobRoutes({ 'GET /v1/models': musicState(compute2, 'stopped') }));
		await expect(backend().generate(request)).resolves.toBeTruthy();
		use({ 'GET /v1/models': musicState(compute2, 'failed') });
		const err = await backend()
			.generate(request)
			.catch((e) => e);
		expect(err).toBeInstanceOf(MusicBackendError);
		expect(err.message).toBe('ace-gpu2 is failed — check it in llama-toolchest.');
	});

	it('passes on a failed job and toolchest’s own refusal', async () => {
		use(
			jobRoutes({
				[`GET ${JOB}`]: { id: '3f9a1c0d7e2b4a61', status: 'failed', error: 'synthesizing: boom' }
			})
		);
		await expect(backend().generate(request)).rejects.toThrow(
			'llama-toolchest: synthesizing: boom'
		);
		use(
			jobRoutes({
				'POST /v1/music/jobs': () => {
					throw { kind: 'rejected', status: 503, body: JSON.stringify(refused) };
				}
			})
		);
		await expect(backend().generate(request)).rejects.toThrow(/backend ace-gpu2 is not running/);
	});

	it('probes into a sentence and lists music instances only', async () => {
		at.model = 'ace-xl';
		use({ 'GET /v1/models': musicState(asmodean, 'stopped') });
		expect(await backend().probe()).toEqual({
			ok: true,
			detail: 'Connected — ace-xl on box:3000 (stopped: it starts when used).',
			models: [{ name: 'ace-xl', label: 'ace-xl — stopped' }]
		});
		use({ 'GET /v1/models': musicState(asmodean, 'running') });
		expect((await backend().probe()).detail).toBe('Connected — ace-xl on box:3000.');
	});

	it('sends a task on a song as a multipart job, with no length', async () => {
		const source = { name: 'song.mp3', hash: 'a'.repeat(64) };
		await backend().generate({
			...request,
			task: 'cover',
			coverStrength: 0.3,
			lyrics: 'la la',
			instrumental: false,
			source
		});
		const args = invokeArgs<{ call: HttpCall; files: unknown[] }>(
			vi.mocked(invoke),
			'toolchest_upload'
		);
		expect(args.call).toMatchObject({ method: 'POST', path: '/v1/music/jobs' });
		expect(args.call.body).toMatchObject({
			model: 'ace-gpu2',
			task_type: 'cover',
			audio_cover_strength: 0.3,
			lyrics: 'la la'
		});
		expect(args.call.body).not.toHaveProperty('duration');
		expect(args.files).toEqual([
			{ field: 'audio', filename: 'song.mp3', hash: 'a'.repeat(64), cache: 'audio', bytes: null }
		]);
		expect(
			httpCalls(vi.mocked(invoke), 'toolchest_json').some((c) => c.path === '/v1/music/jobs')
		).toBe(false);
	});

	it('lists the tasks the chosen model runs, or text2music from an older build', async () => {
		expect((await backend().capabilities()).tasks).toEqual(['text2music']);
		const models = musicState(compute2, 'running');
		for (const m of models.data) {
			if (m.meta?.kind === 'music')
				Object.assign(m.meta, { tasks: ['text2music', 'cover', 'repaint'] });
		}
		use({ 'GET /v1/models': models });
		expect((await backend().capabilities()).tasks).toEqual(['text2music', 'cover', 'repaint']);
	});
});

/** The recorded `/v1/models` with its music instance made an ACE Music one, as toolchest lists it. */
function aceMusicModels() {
	const models = musicState(compute2, 'running');
	for (const m of models.data) {
		if (m.meta?.kind === 'music') {
			Object.assign(m.meta, {
				model_set: 'acemusic-v1-flash',
				tasks: ['text2music', 'cover', 'retake'],
				attribution: { text: 'ACE Music', url: 'https://acemusic.ai' }
			});
		}
	}
	return models;
}

describe('llama-toolchest music on ACE Music', () => {
	beforeEach(() => {
		at.url = 'http://box:3000/';
		at.keyId = 'k1';
		at.model = 'ace-gpu2';
		use(jobRoutes({ 'GET /v1/models': aceMusicModels() }));
	});

	it('keeps the credit its licence asks for with the song, and in the handle', async () => {
		const handles: MusicJobHandle[] = [];
		await backend().generate(request, { onHandle: (h) => handles.push(h) });
		expect(invokeArgs(vi.mocked(invoke), 'audio_store_url')).toMatchObject({
			credit: { text: 'ACE Music', url: 'https://acemusic.ai' }
		});
		expect(handles[0].extra).toEqual({
			keyId: 'k1',
			creditText: 'ACE Music',
			creditUrl: 'https://acemusic.ai',
			retakes: '1'
		});
	});

	it('leaves the job on the server for a retake, and keeps its id with the song', async () => {
		await backend().generate(request);
		expect(invokeArgs(vi.mocked(invoke), 'audio_store_url')).toMatchObject({
			job: { server: 'http://box:3000', model: 'ace-gpu2', id: '3f9a1c0d7e2b4a61' }
		});
		const calls = httpCalls(vi.mocked(invoke), 'toolchest_json');
		expect(calls.some((c) => c.method === 'DELETE')).toBe(false);
	});

	it('sends a retake as the source job and how much to keep, and nothing it refuses', async () => {
		await backend().generate({
			...request,
			task: 'retake',
			sourceJob: 'e66f00',
			retakeFrom: 30
		});
		const post = httpCalls(vi.mocked(invoke), 'toolchest_json').find((c) => c.method === 'POST');
		expect(post?.body).toEqual({
			model: 'ace-gpu2',
			task_type: 'retake',
			source_job: 'e66f00',
			retake_from: 30,
			seed: request.seed,
			output_format: 'mp3'
		});
	});

	it('refuses a song sent with the request before it queues anything', async () => {
		expect((await backend().capabilities()).uploads).toBe(false);
		const source = { name: 'song.mp3', hash: 'a'.repeat(64) };
		await expect(backend().generate({ ...request, task: 'cover', source })).rejects.toMatchObject({
			kind: 'rejected',
			message: expect.stringMatching(/only makes new songs/)
		});
		await expect(backend().generate({ ...request, reference: source })).rejects.toMatchObject({
			kind: 'rejected'
		});
		expect(vi.mocked(invoke).mock.calls.some(([cmd]) => cmd === 'toolchest_upload')).toBe(false);
	});

	it('reads what toolchest says over the guess: its uploads, score and longest song', async () => {
		const models = aceMusicModels();
		for (const m of models.data) {
			if (m.meta?.kind === 'music') {
				Object.assign(m.meta, { uploads: true, score: true, max_duration: 600 });
			}
		}
		use(jobRoutes({ 'GET /v1/models': models }));
		expect(await backend().capabilities()).toMatchObject({
			uploads: true,
			score: true,
			maxSeconds: 600
		});
	});

	it('sends a score cover as JSON with its length, and keeps the score the job wrote', async () => {
		const scored = { ...succeeded, score_url: `${JOB}/score` };
		use(
			jobRoutes({
				'GET /v1/models': aceMusicModels(),
				[`GET ${JOB}`]: scored
			})
		);
		await backend().generate({ ...request, task: 'cover', score: 'X:1\nK:C\nCDEF|' });
		const sent = httpCalls(vi.mocked(invoke), 'toolchest_json').find(
			(c) => c.method === 'POST' && c.path === '/v1/music/jobs'
		)!;
		expect(sent.body).toMatchObject({
			task_type: 'cover',
			score: 'X:1\nK:C\nCDEF|',
			duration: 45,
			lyrics: '[Instrumental]'
		});
		expect(invokeArgs(vi.mocked(invoke), 'audio_store_url')).toMatchObject({
			scoreUrl: `http://box:3000${JOB}/score`
		});
	});

	it('refuses a score cover larger than the model reads, or on a model with no scores', async () => {
		const models = aceMusicModels();
		for (const m of models.data) {
			if (m.meta?.kind === 'music') Object.assign(m.meta, { max_request_bytes: 20 });
		}
		use(jobRoutes({ 'GET /v1/models': models }));
		const cover = { ...request, task: 'cover' as const, score: 'X:1\nK:C\nCDEF|' };
		await expect(backend().generate(cover)).rejects.toMatchObject({
			kind: 'rejected',
			message: expect.stringMatching(/come to \d+ bytes; ace-gpu2 takes at most 20/)
		});
		use(jobRoutes());
		await expect(backend().generate(cover)).rejects.toMatchObject({
			message: "ace-gpu2 can't follow a score."
		});
	});

	it('takes songs on ACE-Step, and stores no credit for it', async () => {
		use(jobRoutes());
		expect((await backend().capabilities()).uploads).toBe(true);
		await backend().generate(request);
		expect(invokeArgs(vi.mocked(invoke), 'audio_store_url')).toMatchObject({ credit: null });
	});
});

describe('llama-toolchest music jobs after a restart', () => {
	beforeEach(() => {
		at.url = 'http://box:3000/';
		at.keyId = 'k1';
		at.model = 'ace-gpu2';
		use(jobRoutes());
	});

	it('reports the job it sent, with the server, instance and key', async () => {
		const handles: MusicJobHandle[] = [];
		await backend().generate(request, { onHandle: (h) => handles.push(h) });
		expect(handles).toEqual([
			{
				backend: 'llama-toolchest',
				baseUrl: 'http://box:3000/',
				id: '3f9a1c0d7e2b4a61',
				model: 'ace-gpu2',
				extra: { keyId: 'k1' }
			}
		]);
	});

	it('follows the job on the server it went to, whatever Settings → Music generation says now', async () => {
		at.url = 'http://elsewhere:3000/';
		at.keyId = null;
		const handle: MusicJobHandle = {
			backend: 'llama-toolchest',
			baseUrl: 'http://box:3000/',
			id: '3f9a1c0d7e2b4a61',
			model: 'ace-gpu2',
			extra: { keyId: 'k1' }
		};
		const result = await backend().resume(handle, request, {
			codeSessionId: 'code-1'
		});
		expect(result).toMatchObject({ hash: HASH, model: 'ace-gpu2', bpm: 82 });
		// Polls of the job, then its delete once the song is kept; nothing is sent again.
		const calls = httpCalls(vi.mocked(invoke), 'toolchest_json').map(
			(c) => `${c.method} ${c.path}`
		);
		expect(new Set(calls)).toEqual(new Set([`GET ${JOB}`, `DELETE ${JOB}`]));
		expect(calls.at(-1)).toBe(`DELETE ${JOB}`);
		const stored = invokeArgs(vi.mocked(invoke), 'audio_store_url');
		expect(stored).toMatchObject({
			url: `http://box:3000${JOB}/audio`,
			apiKey: 'sekrit',
			codeSessionId: 'code-1'
		});
	});

	it('passes on a 404 for a job the server no longer has', async () => {
		use({});
		const handle: MusicJobHandle = {
			backend: 'llama-toolchest',
			baseUrl: 'http://box:3000/',
			id: 'gone',
			model: 'ace-gpu2'
		};
		await expect(backend().resume(handle, request)).rejects.toMatchObject({
			status: 404
		});
	});
});
