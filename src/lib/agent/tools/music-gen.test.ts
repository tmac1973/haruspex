import { describe, it, expect, vi, beforeEach } from 'vitest';

const state = vi.hoisted(() => ({
	backend: 'llama-toolchest',
	generate: vi.fn(),
	uploads: true
}));

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({
		audio_read_bytes: () => new Uint8Array([9, 9]).buffer
	})
);
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		overDefaults: true,
		settings: () => ({
			musicModels:
				state.backend === 'none'
					? []
					: [
							{
								id: 'm',
								name: 'acestep',
								backend: state.backend,
								url: '',
								keyId: null,
								model: 'acestep',
								options: {},
								caps: null,
								capsAt: null,
								renamed: false
							}
						],
			musicDefaultDurationSec: 45
		})
	})
);
vi.mock('#lib/music/index.ts', async (importOriginal) =>
	(await import('#lib/testing/musicBackend.ts')).mockMusicIndex(importOriginal, () => ({
		caps: { tasks: ['text2music', 'cover', 'repaint'], uploads: state.uploads },
		generate: state.generate
	}))
);

import { executeTool, getToolSchemas } from '#lib/agent/tools/index.ts';
import { parseMusicArgs } from './music-gen';
import { MusicBackendError } from '#lib/music/types.ts';
import { makeToolContext } from '#lib/testing/toolContext.ts';
import { invoke } from '@tauri-apps/api/core';
import { allInvokeArgs } from '#lib/testing/invoke.ts';

/** The args of every byte write, whichever flavour of the command, in order. */
function byteWrites() {
	const args = allInvokeArgs<{ dryRun: boolean; bytes: number[] }>(vi.mocked(invoke));
	return vi
		.mocked(invoke)
		.mock.calls.flatMap(([c], i) => (c.startsWith('fs_write_bytes') ? [args[i]] : []));
}

const HASH = 'e'.repeat(64);
const URL = `haruspex-audio://localhost/${HASH}`;
const chat = makeToolContext({ interactive: true, conversationId: 'chat-1' });

const schemas = (o: Parameters<typeof getToolSchemas>[0]) => getToolSchemas(o);
const names = (o: Parameters<typeof getToolSchemas>[0]) => schemas(o).map((s) => s.function.name);
const paramsOf = (o: Parameters<typeof getToolSchemas>[0]) =>
	Object.keys(
		(
			schemas(o).find((s) => s.function.name === 'generate_music')!.function.parameters as {
				properties: Record<string, unknown>;
			}
		).properties
	);

beforeEach(() => {
	state.backend = 'llama-toolchest';
	vi.mocked(invoke).mockReset();
	state.uploads = true;
	state.generate.mockReset().mockResolvedValue({
		hash: HASH,
		url: URL,
		mime: 'audio/mpeg',
		durationSec: 45,
		seed: 7,
		model: 'ace-gpu2',
		bpm: 82,
		key: 'D minor'
	});
});

describe('generate_music is offered', () => {
	it('in Chat with a backend and someone there; with path only given a working folder', () => {
		expect(names({ hasWorkingDir: false, interactive: true })).toContain('generate_music');
		const props = paramsOf({ hasWorkingDir: false, interactive: true });
		expect(props).not.toContain('path');
		expect(props).not.toContain('overwrite');
		expect(paramsOf({ hasWorkingDir: true, interactive: true })).toContain('path');
	});

	it('in the Code tab, with path, unless the session is read-only', () => {
		const code = { hasWorkingDir: true, interactive: true, codeMode: true };
		expect(paramsOf(code)).toContain('path');
		expect(paramsOf({ ...code, codeReadOnly: true })).not.toContain('path');
	});

	it('not in Shell, a Code session’s shell, a subtask, a job, or with no backend', () => {
		expect(names({ hasWorkingDir: true, interactive: true, shellMode: true })).not.toContain(
			'generate_music'
		);
		expect(
			names({ hasWorkingDir: true, interactive: true, codeMode: true, shellMode: true })
		).not.toContain('generate_music');
		expect(names({ hasWorkingDir: false, interactive: false })).not.toContain('generate_music');
		state.backend = 'none';
		expect(names({ hasWorkingDir: false, interactive: true })).not.toContain('generate_music');
	});
});

describe('parseMusicArgs', () => {
	it('defaults the length, titles from the caption, and treats no lyrics as instrumental', () => {
		const a = parseMusicArgs({ caption: 'lo-fi hip hop, rain' }, 30);
		expect(a).toMatchObject({
			req: { title: 'Lo-fi Hip Hop Rain', durationSec: 30, instrumental: true, format: 'mp3' },
			notes: []
		});
	});

	it('takes a seed and a time signature, and refuses bad ones', () => {
		expect(
			parseMusicArgs({ caption: 'x', seed: 4294967295, time_signature: '3/4' }, 30)
		).toMatchObject({ seed: 4294967295, req: { timeSignature: '3' } });
		expect(parseMusicArgs({ caption: 'x', time_signature: '6' }, 30)).toMatchObject({
			seed: undefined,
			req: { timeSignature: '6' }
		});
		expect(parseMusicArgs({ caption: 'x', seed: -1 }, 30)).toMatch(/seed must be a whole number/);
		expect(parseMusicArgs({ caption: 'x', seed: 1.5 }, 30)).toMatch(/seed must be/);
		expect(parseMusicArgs({ caption: 'x', time_signature: '5/4' }, 30)).toBe(
			'time_signature must be 2/4, 3/4, 4/4 or 6/8.'
		);
	});

	it('clamps the length and says so', () => {
		const a = parseMusicArgs({ caption: 'x', duration_seconds: 900 }, 30);
		expect(a).toMatchObject({ req: { durationSec: 600 }, notes: ['Length set to 600 s (5–600).'] });
	});

	it('takes the format from the path, and refuses another extension', () => {
		const a = parseMusicArgs({ caption: 'x', path: 'assets/bgm.wav' }, 30);
		expect(a).toMatchObject({ req: { format: 'wav' }, notes: ['Saved as wav, as the path says.'] });
		expect(parseMusicArgs({ caption: 'x', path: 'bgm.ogg' }, 30)).toBe(
			'path must end in .mp3 or .wav.'
		);
		expect(parseMusicArgs({}, 30)).toBe('generate_music needs a "caption".');
	});
});

describe('generate_music', () => {
	it('makes the song for the chat and gives the model its player line', async () => {
		const out = await executeTool(
			'generate_music',
			{ caption: 'lo-fi, rain', title: 'Rain', lyrics: '[verse]\nhi' },
			chat
		);
		const [req, opts] = state.generate.mock.calls[0];
		expect(req).toMatchObject({ title: 'Rain', instrumental: false, durationSec: 45 });
		expect(opts).toMatchObject({ conversationId: 'chat-1' });
		expect(out.result).toContain(
			'Made "Rain" (45 s, 82 bpm, D minor, seed 7, backend: llama-toolchest).'
		);
		expect(out.result).toContain(`![Rain](${URL})`);
		expect(out.artifacts).toEqual([{ kind: 'audio', mime: 'audio/mpeg', src: URL, title: 'Rain' }]);
	});

	it('makes a song longer than the model says it can as long as it can, and says so', async () => {
		const out = await executeTool(
			'generate_music',
			{ caption: 'ambient', title: 'Long', duration_seconds: 400 },
			chat
		);
		expect(state.generate.mock.calls[0][0]).toMatchObject({ durationSec: 240 });
		expect(out.result).toContain('Length set to 240 s, the longest acestep makes.');
	});

	it('makes the song with the seed asked for, so a follow-up can keep it', async () => {
		await executeTool('generate_music', { caption: 'x', seed: 1234 }, chat);
		expect(state.generate.mock.calls[0][0]).toMatchObject({ seed: 1234 });
	});

	it('refuses a path with no folder to save into, before making anything', async () => {
		const out = await executeTool('generate_music', { caption: 'x', path: 'a.mp3' }, chat);
		expect(out.result).toMatch(/no folder to save into/);
		expect(state.generate).not.toHaveBeenCalled();
	});

	it('in Chat with a working folder, saves the song there too', async () => {
		const withFolder = makeToolContext({
			interactive: true,
			conversationId: 'chat-1',
			workingDir: '/home/me/music'
		});
		const out = await executeTool('generate_music', { caption: 'x', path: 'rain.mp3' }, withFolder);
		// Chat checks for an existing file (and would ask) instead of a dry run.
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('fs_path_exists', {
			workdir: '/home/me/music',
			relPath: 'rain.mp3'
		});
		expect(byteWrites()).toHaveLength(0);
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('fs_save_cached_audio', {
			hash: HASH,
			workdir: '/home/me/music',
			relPath: 'rain.mp3',
			overwrite: false
		});
		expect(state.generate.mock.calls[0][1]).toMatchObject({ conversationId: 'chat-1' });
		expect(out.result).toContain('Wrote');
	});

	it('in a Code session, checks the path first, then writes the song there', async () => {
		const code = makeToolContext({
			interactive: true,
			codeSessionId: 'cs-1',
			workingDir: '/proj'
		});
		const out = await executeTool('generate_music', { caption: 'x', path: 'assets/bgm.mp3' }, code);
		expect(byteWrites().map((a) => a.dryRun)).toEqual([true]);
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('fs_save_cached_audio', {
			hash: HASH,
			workdir: '/proj',
			relPath: '/proj/assets/bgm.mp3',
			overwrite: false
		});
		expect(state.generate.mock.calls[0][1]).toMatchObject({ codeSessionId: 'cs-1' });
		expect(out.result).toContain('Wrote');
	});

	it('passes a cancel through, and turns a failure into a sentence', async () => {
		state.generate.mockRejectedValueOnce(new MusicBackendError('cancelled', 'Cancelled.'));
		await expect(executeTool('generate_music', { caption: 'x' }, chat)).rejects.toMatchObject({
			kind: 'cancelled'
		});
		state.generate.mockRejectedValueOnce(
			new MusicBackendError('unconfigured', 'ace-gpu2 is stopped — start it in llama-toolchest.')
		);
		const out = await executeTool('generate_music', { caption: 'x' }, chat);
		expect(out.result).toContain('Could not make it: ace-gpu2 is stopped');
	});

	it('refuses a score when no model takes one, before reading it', async () => {
		const out = await executeTool(
			'generate_music',
			{ caption: 'jazz', score: 'tune.abc' },
			makeToolContext({ interactive: true, conversationId: 'c', workingDir: '/music' })
		);
		expect(out.result).toContain(
			'None of the music models in Settings → Music generation can follow a score. Leave out score.'
		);
		expect(vi.mocked(invoke).mock.calls.some(([cmd]) => cmd === 'fs_read_bytes')).toBe(false);
		expect(state.generate).not.toHaveBeenCalled();
	});

	it('refuses a score with a style_reference', async () => {
		const out = await executeTool(
			'generate_music',
			{ caption: 'jazz', score: 'tune.abc', style_reference: 'attached' },
			chat
		);
		expect(out.result).toContain('Give score or style_reference, not both.');
	});

	it("refuses a style_reference the model can't take, before reading the song", async () => {
		state.uploads = false;
		const out = await executeTool(
			'generate_music',
			{ caption: 'lo-fi', style_reference: 'first.mp3' },
			chat
		);
		expect(out.result).toContain(
			'None of the music models in Settings → Music generation can take a song to work from. Leave out style_reference.'
		);
		expect(state.generate).not.toHaveBeenCalled();
		expect(vi.mocked(invoke)).not.toHaveBeenCalled();
	});

	it('is refused at run time with no backend', async () => {
		state.backend = 'none';
		const out = await executeTool('generate_music', { caption: 'x' }, chat);
		expect(out.result).toContain('Settings → Music generation');
	});
});
