import { describe, it, expect, vi, beforeEach } from 'vitest';

/** The music model's server and synthesis model, as its entry in Settings keeps them. */
const at = vi.hoisted(() => ({ url: 'http://box:8083/', model: '' }));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, { settings: {} })
);
vi.mock('#lib/utils/async.ts', () => ({ sleep: () => Promise.resolve() }));

import asmodean from './fixtures/props-asmodean.json';
import composed from './fixtures/lm-result.json';
import { aceMusicFor } from './backend';
import { musicModel } from '#lib/testing/musicModels.ts';
import { invoke } from '@tauri-apps/api/core';
import {
	allInvokeArgs,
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

type Answer = HttpAnswer;

/** The backend for the entry `at` describes now. */
const backend = () => aceMusicFor(musicModel('ace-server', { url: at.url, model: at.model }));

const HASH = 'c'.repeat(64);
const DIT = 'acestep-v15-xl-sft-Q8_0.gguf';

function use(answers: Record<string, Answer>) {
	vi.mocked(invoke)
		.mockReset()
		.mockImplementation(
			invokeRouter({
				comfy_cancel: null,
				audio_store_url: { hash: HASH, mime: 'audio/mpeg', bytes: 1024 },
				ace_json: httpRouter(answers, NOPE),
				ace_upload: httpRouter(answers, NOPE)
			})
		);
}

const NOPE = '{"error":"nope"}';

/** A server that composes as `lm`, then synthesizes as `syn`, each running once. */
function songRoutes(extra: Record<string, Answer> = {}): Record<string, Answer> {
	const once = () => {
		let n = 0;
		return () => ({ status: n++ === 0 ? 'running' : 'done' });
	};
	return {
		'GET /props': asmodean,
		'POST /lm': { id: 'lm' },
		'GET /job?id=lm': once(),
		'GET /job?id=lm&result=1': composed,
		'POST /synth': { id: 'syn' },
		'GET /job?id=syn': once(),
		...extra
	};
}

function sent(method: string, path: string) {
	return httpCalls(vi.mocked(invoke), 'ace_json').find(
		(c) => c.method === method && c.path === path
	)?.body;
}

const request: MusicRequest = {
	title: 'Rain',
	caption: 'lo-fi, rain',
	instrumental: true,
	durationSec: 15,
	seed: 42,
	format: 'wav'
};

describe('ace-server music backend', () => {
	beforeEach(() => {
		at.url = 'http://box:8083/';
		at.model = '';
		use(songRoutes());
	});

	it('composes, synthesizes the composed request, and keeps the song', async () => {
		const seen: MusicProgress[] = [];
		const result = await backend().generate(request, {
			conversationId: 'chat-1',
			onProgress: (p) => seen.push(p)
		});
		expect([...new Set(seen.map((p) => p.phase))]).toEqual(['composing', 'synthesizing', 'saving']);
		expect(sent('POST', '/lm')).toEqual({
			caption: 'lo-fi, rain',
			lyrics: '[Instrumental]',
			duration: 15,
			seed: 42,
			lm_seed: 42,
			use_cot_caption: false
		});
		// The composed request goes on whole, audio codes and all.
		expect(sent('POST', '/synth')).toEqual({ ...composed[0], output_format: 'wav16' });
		expect(result).toMatchObject({
			hash: HASH,
			durationSec: 15,
			seed: 42,
			bpm: 86,
			key: 'C major',
			model: DIT
		});
		const stored = invokeArgs(vi.mocked(invoke), 'audio_store_url');
		expect(stored).toEqual({
			url: 'http://box:8083/job?id=syn&result=1',
			apiKey: null,
			mimeHint: 'audio/wav',
			title: 'Rain',
			conversationId: 'chat-1',
			codeSessionId: null
		});
	});

	it('names the chosen model to synthesis', async () => {
		at.model = DIT;
		await backend().generate(request);
		expect(sent('POST', '/synth')?.synth_model).toBe(DIT);
	});

	it('cancels the job in flight on the server when the turn is cancelled', async () => {
		const controller = new AbortController();
		use(
			songRoutes({
				'GET /job?id=lm': () => {
					controller.abort();
					return { status: 'running' };
				},
				'POST /job?id=lm&cancel=1': { status: 'cancelled' }
			})
		);
		await expect(backend().generate(request, { signal: controller.signal })).rejects.toMatchObject({
			kind: 'cancelled'
		});
		expect(
			allInvokeArgs<{ call?: HttpCall }>(vi.mocked(invoke)).some(
				(a) => a?.call?.path === '/job?id=lm&cancel=1'
			)
		).toBe(true);
		expect(sent('POST', '/synth')).toBeUndefined();
	});

	it('says which stage failed', async () => {
		use(songRoutes({ 'GET /job?id=syn': { status: 'failed' } }));
		await expect(backend().generate(request)).rejects.toThrow('ace-server: synthesis failed.');
	});

	it('refuses a model the server does not have, before starting a job', async () => {
		at.model = 'gone.gguf';
		const err = await backend()
			.generate(request)
			.catch((e) => e);
		expect(err).toBeInstanceOf(MusicBackendError);
		expect(err.message).toBe(
			'gone.gguf is not on box:8083 any more — Settings → Music generation.'
		);
		expect(sent('POST', '/lm')).toBeUndefined();
	});

	it('probes into a sentence and lists the synthesis models', async () => {
		expect(await backend().probe()).toEqual({
			ok: true,
			detail: `Connected — ${DIT} on box:8083.`,
			models: [{ name: DIT, label: DIT }]
		});
		use({ 'GET /props': { status: 'ok' } });
		expect((await backend().probe()).detail).toBe('box:8083 is not an ace-server.');
		use({
			'GET /props': () => {
				throw { kind: 'unreachable', message: 'down' };
			}
		});
		expect((await backend().probe()).detail).toBe("Can't reach box:8083.");
		at.url = ' ';
		expect((await backend().probe()).detail).toBe(
			'No server address — Settings → Music generation.'
		);
	});

	it('sends a task on a song straight to /synth with the song, skipping composing', async () => {
		const seen: MusicProgress[] = [];
		const result = await backend().generate(
			{
				...request,
				task: 'repaint',
				repaintStart: 30,
				repaintEnd: 50,
				durationSec: 50,
				source: { name: 'song.mp3', hash: 'a'.repeat(64) },
				reference: { name: 'voice.wav', bytes: [1, 2] }
			},
			{ onProgress: (p) => seen.push(p) }
		);
		expect(sent('POST', '/lm')).toBeUndefined();
		expect([...new Set(seen.map((p) => p.phase))]).toEqual(['synthesizing', 'saving']);
		const args = invokeArgs<{ call: HttpCall; files: Array<{ field: string }> }>(
			vi.mocked(invoke),
			'ace_upload'
		);
		expect(args.call).toMatchObject({ method: 'POST', path: '/synth' });
		expect(args.call.body).toEqual({
			caption: 'lo-fi, rain',
			lyrics: '[Instrumental]',
			seed: 42,
			output_format: 'wav16',
			task_type: 'repaint',
			repainting_start: 30,
			repainting_end: 50
		});
		expect(args.files.map((f) => f.field)).toEqual(['audio', 'ref_audio']);
		expect(result).toMatchObject({ durationSec: 50, seed: 42 });
	});

	it('sends a style reference with synthesis, after composing', async () => {
		use(songRoutes());
		await backend().generate({
			...request,
			reference: { name: 'voice.wav', bytes: [1, 2] }
		});
		expect(sent('POST', '/lm')).toMatchObject({ caption: 'lo-fi, rain' });
		const args = invokeArgs<{ call: HttpCall; files: Array<{ field: string }> }>(
			vi.mocked(invoke),
			'ace_upload'
		);
		expect(args.call).toMatchObject({ method: 'POST', path: '/synth' });
		expect(args.files.map((f) => f.field)).toEqual(['ref_audio']);
	});

	it('runs every task on a base model, and no instrument tasks on SFT or turbo', async () => {
		// The recorded server loaded XL SFT.
		expect((await backend().capabilities()).tasks).toEqual(['text2music', 'cover', 'repaint']);
		at.model = 'acestep-v15-turbo-Q8_0.gguf';
		expect((await backend().capabilities()).tasks).toEqual(['text2music', 'cover', 'repaint']);
		at.model = 'acestep-v15-xl-base-Q8_0.gguf';
		expect((await backend().capabilities()).tasks).toEqual([
			'text2music',
			'cover',
			'repaint',
			'lego',
			'extract',
			'complete'
		]);
	});
});

describe('ace-server music jobs after a restart', () => {
	beforeEach(() => {
		at.url = 'http://box:8083/';
		at.model = '';
		use(songRoutes());
	});

	it('reports the composing job, then the synthesis job with what composing settled', async () => {
		const handles: MusicJobHandle[] = [];
		await backend().generate(request, { onHandle: (h) => handles.push(h) });
		expect(handles).toEqual([
			{
				backend: 'ace-server',
				baseUrl: 'http://box:8083',
				id: 'lm',
				model: DIT,
				stage: 'lm',
				extra: { synthModel: '' }
			},
			{
				backend: 'ace-server',
				baseUrl: 'http://box:8083',
				id: 'syn',
				model: DIT,
				stage: 'synth',
				facts: { bpm: 86, duration: 15, keyscale: 'C major', seed: 42 },
				extra: { synthModel: '' }
			}
		]);
	});

	it('picks up while composing: waits for it, then synthesizes', async () => {
		at.url = 'http://elsewhere:8083/';
		const handles: MusicJobHandle[] = [];
		const result = await backend().resume(
			{
				backend: 'ace-server',
				baseUrl: 'http://box:8083',
				id: 'lm',
				model: DIT,
				stage: 'lm',
				extra: { synthModel: '' }
			},
			request,
			{ onHandle: (h) => handles.push(h) }
		);
		expect(sent('POST', '/lm')).toBeUndefined();
		expect(sent('POST', '/synth')).toEqual({ ...composed[0], output_format: 'wav16' });
		expect(handles.map((h) => h.stage)).toEqual(['synth']);
		expect(result).toMatchObject({ hash: HASH, bpm: 86, key: 'C major', model: DIT });
	});

	it('picks up while synthesizing: follows it and keeps the song', async () => {
		const result = await backend().resume(
			{
				backend: 'ace-server',
				baseUrl: 'http://box:8083',
				id: 'syn',
				model: DIT,
				stage: 'synth',
				facts: { bpm: 90, keyscale: 'A minor', seed: 7 }
			},
			request
		);
		expect(sent('POST', '/synth')).toBeUndefined();
		expect(result).toMatchObject({ hash: HASH, bpm: 90, key: 'A minor', seed: 7, durationSec: 15 });
	});

	it('passes on a 404 at once for a job the server no longer has', async () => {
		use({});
		await expect(
			backend().resume(
				{ backend: 'ace-server', baseUrl: 'http://box:8083', id: 'x', model: DIT, stage: 'synth' },
				request
			)
		).rejects.toMatchObject({ status: 404 });
		const polls = vi.mocked(invoke).mock.calls.filter(([c]) => c === 'ace_json');
		expect(polls).toHaveLength(1);
	});
});
