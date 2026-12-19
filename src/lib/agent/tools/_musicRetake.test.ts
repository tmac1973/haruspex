import { invoke } from '@tauri-apps/api/core';
import { describe, it, expect, vi, beforeEach } from 'vitest';

const state = vi.hoisted(() => ({
	entries: [] as Record<string, unknown>[]
}));

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({})
);
vi.mock('#lib/music/entries.ts', () => ({ musicEntries: () => state.entries }));

import { NO_JOB, RETAKE_WITHIN_MS, parseRetakeArgs } from './_musicRetake';
import { invokeRouter } from '#lib/testing/invoke.ts';

const HASH = 'a'.repeat(64);
const NOW = 1_800_000_000_000;
const job = { server: 'http://box:3000', model: 'acemusic-gpu1', id: 'e66f', madeAt: NOW - 60_000 };
const song = { input: { name: 'song.mp3', hash: HASH }, seconds: 120 };
const entry = (name: string, url: string, model: string) => ({
	id: name,
	name,
	backend: 'llama-toolchest',
	url,
	keyId: null,
	model,
	options: {},
	caps: { tasks: ['text2music', 'cover', 'retake'], uploads: false },
	capsAt: 1,
	renamed: false
});

function kept(found: typeof job | null) {
	vi.mocked(invoke)
		.mockReset()
		.mockImplementation(invokeRouter({ audio_job: found }));
}

beforeEach(() => {
	state.entries = [
		entry('XL base', 'http://box:3000/', 'ace-step-xl-base'),
		entry('ACE Music', 'http://box:3000/', 'acemusic-gpu1')
	];
	kept(job);
});

describe('parseRetakeArgs', () => {
	it('starts from the song’s job, on the model that made it', async () => {
		const got = await parseRetakeArgs({ start_seconds: 30, seed: 9 }, song, NOW);
		expect(got).toMatchObject({
			model: 'ACE Music',
			seed: 9,
			req: { task: 'retake', sourceJob: 'e66f', retakeFrom: 30, durationSec: 120 }
		});
		expect(invoke).toHaveBeenCalledWith('audio_job', { hash: HASH });
	});

	it('refuses a song with no job, or one too old to retake', async () => {
		kept(null);
		expect(await parseRetakeArgs({ start_seconds: 30 }, song, NOW)).toBe(NO_JOB);
		const file = { input: { name: 'a.mp3', bytes: [1] }, seconds: 120 };
		expect(await parseRetakeArgs({ start_seconds: 30 }, file, NOW)).toBe(NO_JOB);
		kept({ ...job, madeAt: NOW - RETAKE_WITHIN_MS - 1 });
		expect(await parseRetakeArgs({ start_seconds: 30 }, song, NOW)).toMatch(
			/^llama-toolchest keeps/
		);
	});

	it('refuses when the model that made it is gone, or the cut is outside the song', async () => {
		expect(await parseRetakeArgs({}, song, NOW)).toMatch(/^retake needs start_seconds/);
		expect(await parseRetakeArgs({ start_seconds: 119.5 }, song, NOW)).toMatch(
			/^start_seconds must be/
		);
		state.entries = [entry('Other', 'http://elsewhere:3000', 'acemusic-gpu1')];
		expect(await parseRetakeArgs({ start_seconds: 30 }, song, NOW)).toMatch(
			/acemusic-gpu1, is not in Settings → Music generation/
		);
	});
});
