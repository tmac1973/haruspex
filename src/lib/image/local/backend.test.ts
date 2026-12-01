import { describe, it, expect, vi, beforeEach } from 'vitest';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);
const settings = vi.hoisted(() => ({ imageModels: [] as ImageModelEntry[] }));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings
	})
);

import { engineSetupMessage, localBackend } from './backend';
import { invoke } from '@tauri-apps/api/core';
import { invokeArgs, invokeCalls, invokeRouter } from '#lib/testing/invoke.ts';
import type { ImageModelEntry } from '#lib/image/types.ts';
import { imageModel } from '#lib/testing/imageModels.ts';

const useModel = (model: string) => {
	settings.imageModels = [imageModel('local', { model })];
};
beforeEach(() => useModel('ming'));

/** What `image_engine_request` carries: a path on sd-server and a JSON body. */
interface EngineRequest {
	path: string;
	body: string;
}

describe('engineSetupMessage', () => {
	it('says what is missing and what to do, not just a fragment', () => {
		// The Rust detail for a missing engine is "sd-server"; that alone was
		// what the user saw.
		expect(engineSetupMessage('SidecarMissing', 'sd-server')).toBe(
			'The bundled image engine is missing (sd-server). Reinstall Haruspex, or in a ' +
				'development checkout run ./scripts/fetch-sdcpp.sh.'
		);
		expect(engineSetupMessage('ModelMissing', '/m/sd15.safetensors')).toMatch(
			/not on disk \(\/m\/sd15\.safetensors\) — download it again in Settings → Image generation/
		);
		expect(engineSetupMessage('NoModel', '')).toMatch(/Settings → Image generation/);
	});

	it('leaves the failures that are not set-up to the caller', () => {
		expect(engineSetupMessage('Timeout', 'no answer')).toBeNull();
		expect(engineSetupMessage(undefined, 'boom')).toBeNull();
	});
});

describe('generate', () => {
	const baseRoutes = {
		image_clear_canvas: [1, 2, 3],
		image_seam_inputs: { rolled: [4, 5, 6], mask: [7, 8, 9] },
		image_seam_finish: [9, 9, 9],
		image_engine_request: (args?: Record<string, unknown>) =>
			JSON.stringify({ images: ['AQID'], info: '{"seed":1315950276653264100}', args })
	};
	beforeEach(() => {
		vi.mocked(invoke).mockReset().mockImplementation(invokeRouter(baseRoutes, undefined));
	});
	const sent = () => {
		const call = invokeArgs<EngineRequest>(vi.mocked(invoke), 'image_engine_request');
		return { path: call.path, body: JSON.parse(call.body) };
	};

	it('starts the engine on the catalogue id, not a file path', async () => {
		useModel('ming');
		await localBackend.generate({ prompt: 'a coin', width: 64, height: 64, seed: 1 });
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('image_engine_start', { modelId: 'ming' });
	});

	it('makes Ming transparent from a clear canvas AND its RGBA phrase', async () => {
		useModel('ming');
		const r = await localBackend.generate({
			prompt: 'a coin',
			width: 1024,
			height: 1024,
			seed: 1,
			transparent: true
		});
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('image_clear_canvas', {
			width: 1024,
			height: 1024
		});
		const { path, body } = sent();
		expect(path).toBe('/sdapi/v1/img2img');
		expect(body.init_images).toEqual(['AQID']);
		expect(body.prompt).toMatch(/^RGBA, 4-channel, transparent background\. a coin/);
		expect(body).toMatchObject({ steps: 12, cfg_scale: 1 });
		expect(r.meta).toMatchObject({ seed: 1, model: 'ming', backend: 'local' });
	});

	it('picks a seed for an unpinned request, sends it and reports that one', async () => {
		// The engine's own pick is 64-bit, which JSON.parse rounds (#1506);
		// the mock answers with one, and the reported seed must not be it.
		useModel('qwen21');
		const r = await localBackend.generate({ prompt: 'a coin', width: 64, height: 64, seed: null });
		const { body } = sent();
		expect(Number.isSafeInteger(body.seed)).toBe(true);
		expect(body.seed).toBeGreaterThanOrEqual(0);
		expect(body.seed).toBeLessThan(2 ** 31);
		expect(r.meta.seed).toBe(body.seed);
	});

	it('makes Qwen transparent by prompt alone, from noise', async () => {
		useModel('qwen21');
		await localBackend.generate({
			prompt: 'a coin',
			width: 512,
			height: 512,
			seed: 1,
			transparent: true
		});
		const { path, body } = sent();
		expect(path).toBe('/sdapi/v1/txt2img');
		expect(body.init_images).toBeUndefined();
		expect(body.prompt).toMatch(/^This is an RGBA format image with transparency\. a coin/);
		expect(body.steps).toBe(8);
		expect(vi.mocked(invoke)).not.toHaveBeenCalledWith('image_clear_canvas', expect.anything());
	});

	it('tiles by rolling, repainting the seams through the mask, and blending back', async () => {
		useModel('ming');
		const r = await localBackend.generate({
			prompt: 'cobblestones',
			width: 1024,
			height: 1024,
			seed: 1,
			seamless: true
		});
		const calls = invokeCalls<EngineRequest>(vi.mocked(invoke), 'image_engine_request');
		expect(calls.map((a) => a.path)).toEqual(['/sdapi/v1/txt2img', '/sdapi/v1/img2img']);
		const repaint = JSON.parse(calls[1].body);
		expect(repaint).toMatchObject({
			init_images: ['BAUG'],
			mask: 'BwgJ',
			denoising_strength: 0.75,
			prompt: 'cobblestones'
		});
		// A seed of its own: the base's would redraw the base's layout.
		expect(repaint.seed).toBe(2);
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('image_seam_inputs', { bytes: [1, 2, 3] });
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('image_seam_finish', {
			rolled: [4, 5, 6],
			repainted: [1, 2, 3]
		});
		expect(Array.from(r.images[0].bytes)).toEqual([9, 9, 9]);
		expect(r.meta.seed).toBe(1);
	});

	it('returns the texture it drew, untiled and saying why, when the seam pass fails', async () => {
		useModel('qwen21');
		vi.mocked(invoke).mockImplementation(
			invokeRouter(
				{
					...baseRoutes,
					image_engine_request: (args) => {
						if (String(args?.path).endsWith('img2img')) {
							throw new Error('500 {"error":"generate_image returned no results"}');
						}
						return baseRoutes.image_engine_request(args);
					}
				},
				undefined
			)
		);
		const r = await localBackend.generate({
			prompt: 'grass',
			width: 1024,
			height: 1024,
			seed: 1,
			seamless: true
		});
		expect(Array.from(r.images[0].bytes)).toEqual([1, 2, 3]);
		expect(r.meta.seamFailed).toMatch(/generate_image returned no results/);
	});

	it('draws a tiling texture opaque even when asked for transparency too', async () => {
		useModel('ming');
		await localBackend.generate({
			prompt: 'grass',
			width: 512,
			height: 512,
			seed: 1,
			seamless: true,
			transparent: true
		});
		expect(vi.mocked(invoke)).not.toHaveBeenCalledWith('image_clear_canvas', expect.anything());
		expect(sent().body.prompt).toBe('grass');
	});

	it("retries the engine's transient empty result, and gives up after three", async () => {
		useModel('ming');
		vi.useFakeTimers();
		try {
			const empty = new Error(
				'The image engine refused /sdapi/v1/img2img (500 Internal Server Error): ' +
					'{"error":"generate_image returned no results"}'
			);
			let fails = 2;
			vi.mocked(invoke).mockImplementation(
				invokeRouter(
					{
						...baseRoutes,
						image_engine_request: (args) => {
							if (fails-- > 0) throw empty;
							return baseRoutes.image_engine_request(args);
						}
					},
					undefined
				)
			);
			const ok = localBackend.generate({ prompt: 'a coin', width: 64, height: 64, seed: 1 });
			await vi.runAllTimersAsync();
			await expect(ok).resolves.toBeTruthy();

			fails = 3;
			const failed = localBackend.generate({ prompt: 'a coin', width: 64, height: 64, seed: 1 });
			const settled = expect(failed).rejects.toThrow(/generate_image returned no results/);
			await vi.runAllTimersAsync();
			await settled;
			expect(invokeCalls(vi.mocked(invoke), 'image_engine_request').length).toBe(6);
		} finally {
			vi.useRealTimers();
		}
	});

	it('does not retry other engine failures', async () => {
		useModel('ming');
		vi.mocked(invoke).mockImplementation(
			invokeRouter(
				{
					...baseRoutes,
					image_engine_request: () => {
						throw new Error('connection refused');
					}
				},
				undefined
			)
		);
		await expect(
			localBackend.generate({ prompt: 'a coin', width: 64, height: 64, seed: 1 })
		).rejects.toThrow(/connection refused/);
		expect(invokeCalls(vi.mocked(invoke), 'image_engine_request').length).toBe(1);
	});

	it('refuses an id it cannot run, before starting anything', async () => {
		useModel('sdxl');
		await expect(
			localBackend.generate({ prompt: 'a coin', width: 64, height: 64, seed: 1 })
		).rejects.toMatchObject({ kind: 'unconfigured' });
		expect(vi.mocked(invoke)).not.toHaveBeenCalledWith('image_engine_start', expect.anything());
	});
});

describe('edits', () => {
	const models = (canEdit: boolean) => [
		{ id: 'ming', can_edit: false },
		{ id: 'qwen21', can_edit: canEdit }
	];
	const routes = (canEdit: boolean) => ({
		image_models: models(canEdit),
		image_read_bytes: () => new Uint8Array([1, 2, 3]).buffer,
		image_engine_request: () => JSON.stringify({ images: ['AQID'], info: '{}' })
	});
	const sent = () => {
		const call = invokeArgs<EngineRequest>(vi.mocked(invoke), 'image_engine_request');
		return { path: call.path, body: JSON.parse(call.body) };
	};
	const edit = {
		prompt: 'make it night',
		width: 1024,
		height: 768,
		seed: 3,
		transparent: true,
		edit: {
			images: [
				{ name: 'a.png', hash: 'a'.repeat(64) },
				{ name: 'b.png', bytes: [4, 5, 6] }
			]
		}
	};

	it('says Qwen can edit once its vision weights are on disk, and Ming never', async () => {
		useModel('qwen21');
		vi.mocked(invoke)
			.mockReset()
			.mockImplementation(invokeRouter(routes(true), undefined));
		expect(await localBackend.capabilities()).toMatchObject({ edit: true, maxEditImages: 3 });
		vi.mocked(invoke)
			.mockReset()
			.mockImplementation(invokeRouter(routes(false), undefined));
		expect(await localBackend.capabilities()).toMatchObject({ edit: false, maxEditImages: 0 });
		useModel('ming');
		expect(await localBackend.capabilities()).toMatchObject({ edit: false });
	});

	it('sends the pictures as extra_images on txt2img, with no clear start or RGBA phrase', async () => {
		useModel('qwen21');
		vi.mocked(invoke)
			.mockReset()
			.mockImplementation(invokeRouter(routes(true), undefined));
		await localBackend.generate(edit);
		const { path, body } = sent();
		expect(path).toBe('/sdapi/v1/txt2img');
		expect(body.extra_images).toEqual(['AQID', 'BAUG']);
		expect(body).toMatchObject({ prompt: 'make it night', width: 1024, height: 768, steps: 8 });
		expect(body.init_images).toBeUndefined();
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('image_read_bytes', { hash: 'a'.repeat(64) });
		expect(vi.mocked(invoke)).not.toHaveBeenCalledWith('image_clear_canvas', expect.anything());
	});

	it('refuses an edit without the vision weights, saying where to get them', async () => {
		useModel('qwen21');
		vi.mocked(invoke)
			.mockReset()
			.mockImplementation(invokeRouter(routes(false), undefined));
		await expect(localBackend.generate(edit)).rejects.toMatchObject({
			kind: 'unconfigured',
			message: expect.stringContaining('Add editing')
		});
		expect(vi.mocked(invoke).mock.calls.some(([c]) => c === 'image_engine_request')).toBe(false);
	});
});

describe('upscale', () => {
	const routes = (downloaded: boolean) => ({
		image_models: [{ id: 'ming', can_edit: false }],
		image_upscaler: { downloaded },
		image_read_bytes: () => new Uint8Array([1, 2, 3]).buffer,
		image_engine_upscale: () => 'BAUG'
	});

	it('says it can upscale once the upscaler is downloaded', async () => {
		useModel('ming');
		vi.mocked(invoke)
			.mockReset()
			.mockImplementation(invokeRouter(routes(true), undefined));
		expect(await localBackend.capabilities()).toMatchObject({ upscale: true });
		vi.mocked(invoke)
			.mockReset()
			.mockImplementation(invokeRouter(routes(false), undefined));
		expect(await localBackend.capabilities()).toMatchObject({ upscale: false });
	});

	it('starts the engine and hands the cached picture to image_engine_upscale', async () => {
		useModel('ming');
		vi.mocked(invoke)
			.mockReset()
			.mockImplementation(invokeRouter(routes(true), undefined));
		const out = await localBackend.upscale!({ name: 'a.png', hash: 'a'.repeat(64) });
		expect(Array.from(out)).toEqual([4, 5, 6]);
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('image_engine_start', { modelId: 'ming' });
		const call = invokeArgs<{ image: string }>(vi.mocked(invoke), 'image_engine_upscale');
		expect(call.image).toBe('AQID');
		expect(vi.mocked(invoke).mock.calls.some(([c]) => c === 'image_engine_request')).toBe(false);
	});

	it('passes on why the engine could not upscale', async () => {
		useModel('ming');
		vi.mocked(invoke)
			.mockReset()
			.mockImplementation(
				invokeRouter(
					{
						...routes(true),
						image_engine_upscale: () => {
							throw new Error('The upscale failed: out of memory');
						}
					},
					undefined
				)
			);
		await expect(
			localBackend.upscale!({ name: 'a.png', hash: 'a'.repeat(64) })
		).rejects.toMatchObject({
			kind: 'rejected',
			message: expect.stringContaining('out of memory')
		});
	});

	it('refuses without the upscaler, saying where to get it', async () => {
		vi.mocked(invoke)
			.mockReset()
			.mockImplementation(invokeRouter(routes(false), undefined));
		await expect(localBackend.upscale!({ name: 'a.png', bytes: [1] })).rejects.toMatchObject({
			kind: 'unconfigured',
			message: expect.stringContaining('Settings → Image generation → Bundled engine')
		});
	});
});
