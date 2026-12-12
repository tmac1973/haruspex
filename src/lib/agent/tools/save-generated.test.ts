import { describe, it, expect, vi, beforeEach } from 'vitest';

const state = vi.hoisted(() => ({
	ask: vi.fn(),
	existing: new Set<string>()
}));
vi.mock('@tauri-apps/api/core', async () => {
	const { mockTauriCore } = await import('#lib/testing/invoke.ts');
	return mockTauriCore({}, (cmd: string, args: Record<string, unknown>) => {
		if (cmd === 'audio_read_bytes' || cmd === 'image_read_bytes') {
			if (args.hash === 'f'.repeat(64)) throw 'not found';
			return new Uint8Array(cmd === 'image_read_bytes' ? [137, 80] : [1, 2, 3]).buffer;
		}
		if (cmd === 'fs_save_cached_image' && args.hash === 'f'.repeat(64)) {
			throw 'That picture is no longer cached; make it again.';
		}
		if (cmd === 'fs_save_cached_audio' && args.hash === 'f'.repeat(64)) {
			throw 'That file is no longer cached; make it again.';
		}
		if (cmd === 'fs_path_exists') return state.existing.has(String(args.relPath));
		if (cmd === 'fs_find_available_path') return 'rain (1).mp3';
		return null;
	});
});
vi.mock('#lib/stores/fileConflict.svelte.ts', () => ({ askFileConflict: state.ask }));

import { invoke } from '@tauri-apps/api/core';
import { invokeCalls } from '#lib/testing/invoke.ts';
import { executeTool, getToolSchemas } from '#lib/agent/tools/index.ts';
import { makeToolContext } from '#lib/testing/toolContext.ts';
import { updateSettings } from '#lib/stores/settings.ts';
import { imageModel } from '#lib/testing/imageModels.ts';

const SONG = `haruspex-audio://localhost/${'a'.repeat(64)}`;
const PICTURE = `haruspex-img://localhost/${'b'.repeat(64)}`;
const CLIP = `haruspex-video://localhost/${'c'.repeat(64)}`;
const names = (o: Parameters<typeof getToolSchemas>[0]) =>
	getToolSchemas(o).map((s) => s.function.name);
const writes = () => invokeCalls(vi.mocked(invoke), 'fs_write_bytes');
const copies = () => [
	...invokeCalls(vi.mocked(invoke), 'fs_save_cached_audio'),
	...invokeCalls(vi.mocked(invoke), 'fs_save_cached_image')
];

beforeEach(() => {
	state.existing = new Set();
	state.ask.mockReset();
	vi.mocked(invoke).mockReset();
});

describe('save_generated names what can be made here', () => {
	const schema = () =>
		getToolSchemas({ hasWorkingDir: true, interactive: true }).find(
			(s) => s.function.name === 'save_generated'
		)!;

	it('names neither pictures nor videos, nor songs, with none set up', () => {
		updateSettings({ imageModels: [], videoModels: [], musicBackendKind: 'none' });
		const text = JSON.stringify(schema());
		expect(schema().function.description).toBe(
			'Save a recording you made earlier into the working folder, by the URL in its markdown.'
		);
		expect(text).not.toMatch(/picture|video|song|haruspex-img|haruspex-video/);
	});

	it('names a picture once an image model is set up', () => {
		updateSettings({ imageModels: [imageModel('comfyui')], musicBackendKind: 'none' });
		try {
			expect(schema().function.description).toContain('Save a picture or recording');
			expect(JSON.stringify(schema())).toContain('haruspex-img://');
		} finally {
			updateSettings({ imageModels: [] });
		}
	});
});

describe('save_generated is offered', () => {
	it('in Chat with a working folder, and a Code session that can write', () => {
		expect(names({ hasWorkingDir: true, interactive: true })).toContain('save_generated');
		expect(names({ hasWorkingDir: false, interactive: true })).not.toContain('save_generated');
		const code = { hasWorkingDir: true, interactive: true, codeMode: true };
		expect(names(code)).toContain('save_generated');
		expect(names({ ...code, codeReadOnly: true })).not.toContain('save_generated');
		expect(names({ hasWorkingDir: true, interactive: true, shellMode: true })).not.toContain(
			'save_generated'
		);
	});
});

describe('save_generated in Chat', () => {
	const chat = () =>
		makeToolContext({ interactive: true, conversationId: 'c1', workingDir: '/home/me/out' });

	it('saves a song and a picture into the working folder', async () => {
		const song = await executeTool('save_generated', { url: SONG, path: 'rain.mp3' }, chat());
		const pic = await executeTool('save_generated', { url: PICTURE, path: 'fox.png' }, chat());
		expect(song.result).toBe('Saved rain.mp3.');
		expect(pic.result).toBe('Saved fox.png.');
		// Both are copied from the cache in Rust, whatever their size.
		expect(writes()).toEqual([]);
		expect(copies()).toEqual([
			{ hash: 'a'.repeat(64), workdir: '/home/me/out', relPath: 'rain.mp3', overwrite: false },
			{ hash: 'b'.repeat(64), workdir: '/home/me/out', relPath: 'fox.png', overwrite: false }
		]);
	});

	it('saves a video clip from the audio cache, as .webm only', async () => {
		const out = await executeTool('save_generated', { url: CLIP, path: 'fox.webm' }, chat());
		expect(out.result).toBe('Saved fox.webm.');
		expect(invokeCalls(vi.mocked(invoke), 'fs_save_cached_audio')).toEqual([
			{ hash: 'c'.repeat(64), workdir: '/home/me/out', relPath: 'fox.webm', overwrite: false }
		]);
		const wrong = await executeTool('save_generated', { url: CLIP, path: 'fox.mp3' }, chat());
		expect(wrong.result).toMatch(/must end in \.webm/);
	});

	it('asks before replacing a file, whatever the model passed', async () => {
		state.existing.add('rain.mp3');
		state.ask.mockResolvedValueOnce('cancel');
		const out = await executeTool(
			'save_generated',
			{ url: SONG, path: 'rain.mp3', overwrite: true },
			chat()
		);
		expect(state.ask).toHaveBeenCalledWith('rain.mp3', 'c1');
		expect(out.result).toMatch(/User canceled/);
		expect(copies()).toEqual([]);

		state.ask.mockResolvedValueOnce('overwrite');
		await executeTool('save_generated', { url: SONG, path: 'rain.mp3' }, chat());
		expect(copies().at(-1)).toMatchObject({ relPath: 'rain.mp3', overwrite: true });

		state.ask.mockResolvedValueOnce('rename');
		const kept = await executeTool('save_generated', { url: SONG, path: 'rain.mp3' }, chat());
		expect(copies().at(-1)).toMatchObject({ relPath: 'rain (1).mp3', overwrite: false });
		// Said, or a model that asked to overwrite copies it back over rain.mp3.
		expect(kept.result).toBe(
			'Saved rain (1).mp3. rain.mp3 already existed and the user chose Keep both, so this ' +
				"was written as rain (1).mp3. Leave rain.mp3 as it is: don't copy or move the new " +
				'file onto it.'
		);
	});

	it('gives the turn’s slot back before it asks', async () => {
		state.existing.add('rain.mp3');
		const order: string[] = [];
		state.ask.mockImplementationOnce(async () => {
			order.push('ask');
			return 'cancel';
		});
		await executeTool(
			'save_generated',
			{ url: SONG, path: 'rain.mp3' },
			{ ...chat(), releaseSlot: () => order.push('release') }
		);
		expect(order).toEqual(['release', 'ask']);
	});

	it('refuses what it can’t do, before writing anything', async () => {
		for (const [args, ctx, why] of [
			[{ url: 'https://x/a.mp3', path: 'a.mp3' }, chat(), /haruspex-img/],
			[{ url: SONG, path: 'a.png' }, chat(), /\.mp3 or \.wav/],
			[{ url: PICTURE, path: 'a.mp3' }, chat(), /\.png/],
			[{ url: SONG, path: 'a.mp3' }, makeToolContext({ interactive: true }), /working directory/i],
			[
				{ url: SONG, path: 'a.mp3' },
				makeToolContext({ interactive: true, workingDir: '/p', codeReadOnly: true }),
				/read-only/
			]
		] as const) {
			const out = await executeTool('save_generated', args, ctx);
			expect(out.result).toMatch(why);
		}
		expect(writes()).toEqual([]);
		expect(copies()).toEqual([]);
	});

	it('says when the picture or song is gone from the cache', async () => {
		const gone = `haruspex-img://localhost/${'f'.repeat(64)}`;
		const out = await executeTool('save_generated', { url: gone, path: 'old.png' }, chat());
		expect(out.result).toMatch(/picture is no longer cached/);
		const song = `haruspex-audio://localhost/${'f'.repeat(64)}`;
		expect(
			(await executeTool('save_generated', { url: song, path: 'old.mp3' }, chat())).result
		).toMatch(/file is no longer cached/);
	});
});

describe('save_generated in a Code session', () => {
	it('writes into the project after a dry run, replacing only with overwrite', async () => {
		const code = makeToolContext({ interactive: true, codeSessionId: 'cs', workingDir: '/proj' });
		const out = await executeTool('save_generated', { url: SONG, path: 'assets/bgm.mp3' }, code);
		expect(writes().map((w) => [w.relPath, w.dryRun, w.overwrite])).toEqual([
			['/proj/assets/bgm.mp3', true, false]
		]);
		expect(copies()).toEqual([
			{ hash: 'a'.repeat(64), workdir: '/proj', relPath: '/proj/assets/bgm.mp3', overwrite: false }
		]);
		expect(state.ask).not.toHaveBeenCalled();
		expect(out.result).toBe('Saved /proj/assets/bgm.mp3.');
	});
});
