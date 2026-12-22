import { imageModelsFor } from '#lib/testing/imageModels.ts';
import type { ImageBackendKind } from '#lib/image/types.ts';
import { invoke } from '@tauri-apps/api/core';
import { describe, it, expect, vi, beforeEach } from 'vitest';

const state = vi.hoisted(() => ({
	backend: 'local' as ImageBackendKind | 'none',
	pending: null as string | null,
	helpers: {} as Record<string, boolean>,
	make: vi.fn()
}));

vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({
			imageModels: imageModelsFor(state.backend),
			codeHelpers: state.helpers
		}),
		overDefaults: true
	})
);
vi.mock('#lib/assets/single.ts', () => ({
	DEFAULT_SIZE: { sprite: 64, icon: 32, image: 1024 },
	makeSingleAsset: state.make
}));

import { executeTool, getToolSchemas } from '#lib/agent/tools/index.ts';
import type { CodeWriteGuard, ToolContext } from './types';
import { ImageBackendError } from '#lib/image/types.ts';
import { invokeCalls, invokeRouter } from '#lib/testing/invoke.ts';
import { makeToolContext } from '#lib/testing/toolContext.ts';

const PNG = new Uint8Array([0x89, 0x50, 0x4e, 0x47]);
const PALETTE = [0xff0000ff, 0x00ff00ff];

function context(over: Partial<ToolContext> = {}): ToolContext {
	return makeToolContext({
		shellMode: true,
		codeMode: true,
		interactive: true,
		shellCwd: '/home/u/game',
		shellSessionId: 1,
		...over
	});
}
const names = (o: Parameters<typeof getToolSchemas>[0]) =>
	getToolSchemas(o).map((s) => s.function.name);
const calls = (cmd: string) => invokeCalls(vi.mocked(invoke), cmd);
const writes = () => calls('fs_write_bytes_absolute').filter((a) => !a?.dryRun);

beforeEach(() => {
	state.backend = 'local';
	state.pending = null;
	state.helpers = {};
	vi.mocked(invoke)
		.mockReset()
		.mockImplementation(
			invokeRouter({
				shell_pending_command: () => state.pending,
				fs_read_bytes_absolute: () => Array.from(PNG),
				fs_read_bytes: () => Array.from(PNG),
				image_extract_palette: PALETTE
			})
		);
	state.make.mockReset().mockResolvedValue({
		bytes: PNG,
		width: 32,
		height: 32,
		checks: { passed: true, failed: [] },
		notes: [],
		seed: 5,
		model: 'ming'
	});
});

describe('make_asset is offered', () => {
	const code = { hasWorkingDir: false, shellMode: true, codeMode: true, interactive: true };

	it('in Code mode with a backend set up', () => {
		expect(names(code)).toContain('make_asset');
	});

	it('not without an image model, in Code or the Shell', () => {
		state.backend = 'none';
		expect(names(code)).not.toContain('make_asset');
		expect(names({ ...code, shellMode: false })).not.toContain('make_asset');
	});

	it('in the Code tab by its helper, which the Shell does not follow', () => {
		const tab = { ...code, shellMode: false };
		expect(names(tab)).toContain('make_asset');
		expect(names({ ...tab, codeHelpers: ['-assets'] })).not.toContain('make_asset');
		// A list saved before the helper existed leaves it to Settings.
		expect(names({ ...tab, codeHelpers: ['3d'] })).toContain('make_asset');
		state.helpers = { assets: false };
		expect(names(tab)).not.toContain('make_asset');
		expect(names(code)).toContain('make_asset');
	});

	it('not in a read-only session', () => {
		expect(names({ ...code, shellMode: false, codeReadOnly: true })).not.toContain('make_asset');
	});

	it('not when nobody is there to see the result', () => {
		expect(names({ ...code, interactive: false })).not.toContain('make_asset');
	});

	it('not in Chat, which has generate_image instead', () => {
		const chat = names({ hasWorkingDir: true, interactive: true });
		expect(chat).not.toContain('make_asset');
		expect(chat).toContain('generate_image');
		expect(names(code)).not.toContain('generate_image');
	});
});

describe('make_asset', () => {
	it('writes the asset beside the shell, and shows it to the model', async () => {
		const ctx = context();
		const out = await executeTool(
			'make_asset',
			{ kind: 'icon', prompt: 'a gold coin', path: 'assets/coin.png', size: 32 },
			ctx
		);
		expect(state.make.mock.calls[0][0]).toMatchObject({
			kind: 'icon',
			prompt: 'a gold coin',
			size: 32
		});
		expect(writes()[0]).toMatchObject({
			path: '/home/u/game/assets/coin.png',
			bytes: Array.from(PNG),
			overwrite: false
		});
		expect(out.result).toContain('Wrote /home/u/game/assets/coin.png (32×32');
		expect(out.thumbDataUrl).toMatch(/^data:image\/png;base64,/);
		expect(ctx.pendingImages).toHaveLength(1);
	});

	it("keeps a Code session's asset inside its folder", async () => {
		const ctx = context({
			shellMode: false,
			shellCwd: null,
			shellSessionId: null,
			workingDir: '/home/u/game',
			codeSessionId: 'sess-1'
		});
		await executeTool(
			'make_asset',
			{ kind: 'icon', prompt: 'a gold coin', path: 'assets/coin.png', palette_from: 'a.png' },
			ctx
		);
		// The workdir-relative commands, which refuse a path outside the folder.
		expect(calls('fs_write_bytes_absolute')).toHaveLength(0);
		expect(calls('fs_read_bytes')[0]).toMatchObject({ workdir: '/home/u/game' });
		const wrote = calls('fs_write_bytes').filter((a) => !a?.dryRun);
		expect(wrote[0]).toMatchObject({
			workdir: '/home/u/game',
			relPath: '/home/u/game/assets/coin.png'
		});
		// A WSL session's folder is reached through its distro's share.
		vi.mocked(invoke).mockClear();
		await executeTool(
			'make_asset',
			{ kind: 'icon', prompt: 'a gold coin', path: 'coin.png' },
			{ ...ctx, wslDistro: 'Ubuntu' }
		);
		expect(calls('fs_write_bytes')[0]?.workdir).toBe(
			String.raw`\\wsl.localhost\Ubuntu\home\u\game`
		);
	});

	it('does not hand the picture to a model that cannot see', async () => {
		const ctx = context({ visionSupported: false });
		await executeTool('make_asset', { kind: 'sprite', prompt: 'a slime', path: 's.png' }, ctx);
		expect(ctx.pendingImages).toHaveLength(0);
	});

	it('draws in the colours of palette_from', async () => {
		await executeTool(
			'make_asset',
			{ kind: 'sprite', prompt: 'a slime', path: 's.png', palette_from: 'assets/hero.png' },
			context()
		);
		expect(calls('fs_read_bytes_absolute')[0]).toMatchObject({
			path: '/home/u/game/assets/hero.png'
		});
		expect(state.make.mock.calls[0][0].palette).toEqual(PALETTE);
	});

	it('refuses while the terminal is on another host, before drawing', async () => {
		state.pending = 'ssh pi@raspberry';
		const out = await executeTool(
			'make_asset',
			{ kind: 'icon', prompt: 'a coin', path: 'coin.png' },
			context()
		);
		expect(out.result).toMatch(/make_asset did not run/);
		expect(state.make).not.toHaveBeenCalled();
		expect(calls('fs_write_bytes_absolute')).toHaveLength(0);
	});

	it('refuses a file that exists before drawing, and says how to replace it', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				fs_write_bytes_absolute: () => {
					throw 'File already exists: coin.png';
				}
			})
		);
		const out = await executeTool(
			'make_asset',
			{ kind: 'icon', prompt: 'a coin', path: 'coin.png' },
			context()
		);
		expect(out.result).toMatch(/already exists.*overwrite: true/);
		expect(calls('fs_write_bytes_absolute')[0]?.dryRun).toBe(true);
		expect(state.make).not.toHaveBeenCalled();
	});

	it('reports failed checks so the model can decide', async () => {
		state.make.mockResolvedValueOnce({
			bytes: PNG,
			width: 64,
			height: 64,
			checks: { passed: false, failed: ['opaque background'] },
			notes: [],
			seed: 1,
			model: 'ming'
		});
		const out = await executeTool(
			'make_asset',
			{ kind: 'sprite', prompt: 'a slime', path: 's.png' },
			context()
		);
		expect(out.result).toMatch(/failed these checks: opaque background/);
	});

	it('asks for a tiling picture only for kind image', async () => {
		await executeTool(
			'make_asset',
			{ kind: 'image', prompt: 'mossy stone', path: 'm.png', seamless: true },
			context()
		);
		expect(state.make.mock.calls[0][0]).toMatchObject({ kind: 'image', seamless: true });
		await executeTool(
			'make_asset',
			{ kind: 'sprite', prompt: 'a slime', path: 's.png', seamless: true },
			context()
		);
		expect(state.make.mock.calls[1][0].seamless).toBeUndefined();
	});

	it("passes on the backend's word that a picture won't tile", async () => {
		state.make.mockResolvedValueOnce({
			bytes: PNG,
			width: 512,
			height: 512,
			checks: { passed: true, failed: [] },
			notes: ['This backend cannot make tiling textures, so the edges may not wrap.'],
			seed: 3,
			model: 'ming'
		});
		const out = await executeTool(
			'make_asset',
			{ kind: 'image', prompt: 'mossy stone', path: 'm.png', seamless: true },
			context()
		);
		expect(out.result).toMatch(/cannot make tiling textures/);
	});

	it('rejects a kind it does not make', async () => {
		const out = await executeTool(
			'make_asset',
			{ kind: 'model', prompt: 'a chair', path: 'c.glb' },
			context()
		);
		expect(out.result).toMatch(/kind must be one of/);
		expect(state.make).not.toHaveBeenCalled();
	});

	it('sends a texture to draw_texture', async () => {
		for (const kind of ['texture', 'transition']) {
			const out = await executeTool(
				'make_asset',
				{ kind, prompt: 'gravel', path: 'g.png' },
				context()
			);
			expect(out.result).toContain('Textures are drawn with draw_texture.');
		}
		expect(state.make).not.toHaveBeenCalled();
	});

	it('lets a cancel through rather than reporting it as a failure', async () => {
		state.make.mockRejectedValueOnce(new ImageBackendError('cancelled', 'stopped'));
		await expect(
			executeTool('make_asset', { kind: 'icon', prompt: 'a coin', path: 'c.png' }, context())
		).rejects.toBeInstanceOf(ImageBackendError);
	});
});

/** A Code session's checkpoint reads the "Wrote" result (registry/execute.ts). */
describe("make_asset's checkpoint", () => {
	function guarded() {
		const g = {
			acquire: vi.fn(async () => null),
			changed: vi.fn<(paths: string[]) => void>()
		} satisfies CodeWriteGuard;
		const ctx = context({
			shellMode: false,
			shellCwd: null,
			shellSessionId: null,
			workingDir: '/home/u/game',
			codeSessionId: 'sess-1',
			codeWriteGuard: g
		});
		return { g, ctx };
	}

	it('saves the picture it made', async () => {
		const { g, ctx } = guarded();
		await executeTool('make_asset', { kind: 'icon', prompt: 'a coin', path: 'coin.png' }, ctx);
		expect(g.changed).toHaveBeenCalledWith(['coin.png']);
	});

	it('saves nothing when it could not make the picture', async () => {
		state.make.mockRejectedValue(new Error('busy'));
		const { g, ctx } = guarded();
		await executeTool('make_asset', { kind: 'icon', prompt: 'a coin', path: 'coin.png' }, ctx);
		expect(g.changed).toHaveBeenCalledWith([]);
	});
});
