import { describe, it, expect, vi, beforeEach } from 'vitest';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);
const settings = vi.hoisted(() => ({ imageModels: [] as ImageModelEntry[] }));
// The window's canvas isn't in the test DOM; `frame.test.ts` covers the framing.
const frame = vi.hoisted(() => ({ frameMaskedEdit: vi.fn(async (): Promise<unknown> => null) }));
vi.mock('#lib/image/lemonade/frame.ts', () => frame);
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, { settings })
);

import health from './fixtures/health.json';
import systemInfo from './fixtures/system-info.json';
import models from './fixtures/models.json';
import { lemonadeBackend, TRANSPARENCY_LOST } from './backend';
import { invoke } from '@tauri-apps/api/core';
import {
	httpCalls,
	httpRouter,
	invokeArgs,
	invokeCalls,
	invokeRouter,
	type HttpCall
} from '#lib/testing/invoke.ts';
import type { ImageModelEntry, ImageProgress } from '#lib/image/types.ts';
import { imageModel } from '#lib/testing/imageModels.ts';

/** Change the one Lemonade entry, as a user editing it in Settings → Image generation would. */
const editEntry = (over: Partial<ImageModelEntry>) => {
	settings.imageModels = [{ ...settings.imageModels[0], ...over }];
};

const catalogue = [
	{
		id: 'ming',
		name: 'user.Ming-Image-0.2-Design-GGUF',
		description: 'Ming-Image 0.2 Design — transparent sprites, the default (~17 GB)'
	},
	{
		id: 'qwen21',
		name: 'user.Qwen-Image-2.1-Turbo-GGUF',
		description: 'Qwen-Image 2.1 Turbo — transparent by prompt, non-commercial (~10 GB)'
	}
];

interface Call extends HttpCall {
	timeout_ms: number;
}

/** What `lemonade_upload` carries: the request, and the form's file parts. */
interface Upload {
	call: HttpCall & { body: Record<string, unknown> };
	files: Array<Record<string, unknown> & { field: string }>;
}

const generations = () =>
	httpCalls<Call>(vi.mocked(invoke), 'lemonade_json').filter(
		(c) => c.path === '/api/v1/images/generations'
	);

/** The native parameters a generation carried, from its leading block. */
const extrasOf = (call: Call) =>
	JSON.parse(/^<sd_cpp_extra_args>(.*?)<\/sd_cpp_extra_args>/.exec(String(call.body!.prompt))![1]);

// Every block starts from the same server and model: some tests clear them,
// and the suite runs in a shuffled order.
beforeEach(() => {
	settings.imageModels = [imageModel('lemonade', { url: 'http://box:13305', model: 'ming' })];
});

describe('lemonade backend', () => {
	beforeEach(() => {
		vi.mocked(invoke)
			.mockReset()
			.mockImplementation(
				invokeRouter({
					lemonade_catalogue: catalogue,
					image_clear_canvas: [1, 2, 3],
					image_seam_inputs: { rolled: [4, 5, 6], mask: [7, 8, 9] },
					image_seam_finish: [9, 9, 9],
					lemonade_json: httpRouter({
						'GET /api/v1/health': health,
						'GET /api/v1/system-info': systemInfo,
						'GET /api/v1/models?show_all=true': models,
						'POST /api/v1/images/generations': { data: [{ b64_json: 'AQID' }] }
					})
				})
			);
	});

	it('probes a real server’s answers into one sentence and the Model list', async () => {
		expect(await lemonadeBackend.probe()).toEqual({
			ok: true,
			detail: 'Connected — Lemonade 2026.43.3 on AMD Radeon AI PRO R9700 (gfx1201), rocm.',
			// Only what is installed there: the dropdown chooses among these.
			models: [{ name: 'ming', label: 'Ming-Image 0.2 Design' }]
		});
	});

	it('lists the models even when the chosen one is missing or none is chosen', async () => {
		editEntry({ model: 'qwen21' });
		const missing = await lemonadeBackend.probe();
		expect(missing.detail).toMatch(/Qwen-Image 2.1 Turbo is not installed on the server/);
		expect(missing.models).toEqual([{ name: 'ming', label: 'Ming-Image 0.2 Design' }]);
		editEntry({ model: '' });
		const none = await lemonadeBackend.probe();
		expect(none.detail).toMatch(/No model is chosen/);
		expect(none.models).toHaveLength(1);
		editEntry({ url: '' });
		expect(await lemonadeBackend.probe()).toEqual({
			ok: false,
			detail: 'No server address — Settings → Image generation.'
		});
	});

	it('makes Ming transparent from a clear canvas AND its RGBA phrase', async () => {
		const r = await lemonadeBackend.generate({
			prompt: 'a coin',
			width: 1024,
			height: 1024,
			seed: 5,
			transparent: true
		});
		const [call] = generations();
		expect(call.body).toMatchObject({ model: 'user.Ming-Image-0.2-Design-GGUF', seed: 5 });
		expect(String(call.body!.prompt)).toMatch(
			/<\/sd_cpp_extra_args> RGBA, 4-channel, transparent background\. a coin$/
		);
		expect(extrasOf(call)).toMatchObject({
			seed: 5,
			init_image: 'AQID',
			strength: 0.9,
			sample_params: { sample_steps: 12 }
		});
		expect(r.images[0].bytes).toEqual(new Uint8Array([1, 2, 3]));
		expect(r.meta).toMatchObject({ seed: 5, model: 'ming', backend: 'lemonade' });
	});

	it('says so when a transparent Ming request comes back with no transparency', async () => {
		const plain = vi.mocked(invoke).getMockImplementation()!;
		const answer = (clear: number) =>
			vi
				.mocked(invoke)
				.mockImplementation(
					invokeRouter(
						{ image_transparent_fraction: clear },
						(cmd: string, args?: Record<string, unknown>) => plain(cmd, args)
					)
				);
		const coin = { prompt: 'a coin', width: 1024, height: 1024, seed: 5, transparent: true };
		answer(0);
		expect((await lemonadeBackend.generate(coin)).meta.transparencyFailed).toBe(TRANSPARENCY_LOST);
		answer(0.42);
		expect((await lemonadeBackend.generate(coin)).meta.transparencyFailed).toBeUndefined();
		// Not asked for transparency, so not checked.
		answer(0);
		const opaque = await lemonadeBackend.generate({ ...coin, transparent: false });
		expect(opaque.meta.transparencyFailed).toBeUndefined();
		const checks = invokeCalls(vi.mocked(invoke), 'image_transparent_fraction');
		expect(checks).toHaveLength(2);
	});

	it('pins a seed when the request has none, so the recipe records a real one', async () => {
		const r = await lemonadeBackend.generate({ prompt: 'x', width: 64, height: 64, seed: null });
		const [call] = generations();
		expect(Number.isInteger(r.meta.seed) && r.meta.seed >= 0).toBe(true);
		expect(extrasOf(call).seed).toBe(r.meta.seed);
	});

	it('makes Qwen transparent by prompt alone, from noise', async () => {
		editEntry({ model: 'qwen21' });
		await lemonadeBackend.generate({
			prompt: 'a coin',
			width: 512,
			height: 512,
			seed: 1,
			transparent: true
		});
		const [call] = generations();
		expect(String(call.body!.prompt)).toMatch(/This is an RGBA format image/);
		expect(extrasOf(call)).not.toHaveProperty('init_image');
		expect(extrasOf(call).sample_params.sample_steps).toBe(8);
	});

	it('does not claim to tile, and says so when asked to', async () => {
		expect(await lemonadeBackend.capabilities()).toMatchObject({
			transparency: true,
			seamlessTiling: false
		});
		const r = await lemonadeBackend.generate({
			prompt: 'cobbles',
			width: 1024,
			height: 1024,
			seed: 3,
			seamless: true,
			transparent: true
		});
		// One opaque draw: no seam pass, whose start image would crash sd-server.
		expect(generations()).toHaveLength(1);
		expect(extrasOf(generations()[0])).not.toHaveProperty('init_image');
		expect(vi.mocked(invoke)).not.toHaveBeenCalledWith('image_seam_inputs', expect.anything());
		expect(r.meta.seamFailed).toMatch(/cannot make tiling textures/);
	});

	it('says it is loading when another image model is resident', async () => {
		editEntry({ model: 'qwen21' });
		const seen: ImageProgress[] = [];
		await lemonadeBackend.generate(
			{ prompt: 'x', width: 64, height: 64, seed: 1 },
			{ onProgress: (p) => seen.push(p) }
		);
		expect(seen[0].phase).toBe('loading');
	});

	it('refuses to start without a server or a model', async () => {
		editEntry({ model: '' });
		await expect(
			lemonadeBackend.generate({ prompt: 'x', width: 64, height: 64, seed: 1 })
		).rejects.toMatchObject({ kind: 'unconfigured' });
		editEntry({ url: '' });
		await expect(
			lemonadeBackend.generate({ prompt: 'x', width: 64, height: 64, seed: 1 })
		).rejects.toMatchObject({ kind: 'unconfigured' });
	});

	it('passes Lemonade’s own refusal on in words', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				lemonade_catalogue: catalogue,
				lemonade_json: httpRouter({
					'GET /api/v1/health': health,
					'GET /api/v1/system-info': systemInfo,
					'GET /api/v1/models?show_all=true': models,
					'POST /api/v1/images/generations': () => {
						throw {
							kind: 'rejected',
							status: 404,
							body: '{"error":{"message":"Model \'user.Ming-Image-0.2-Design-GGUF\' was not found."}}'
						};
					}
				})
			})
		);
		await expect(
			lemonadeBackend.generate({ prompt: 'x', width: 64, height: 64, seed: 1 })
		).rejects.toMatchObject({
			kind: 'rejected',
			message:
				"Lemonade refused /api/v1/images/generations: Model 'user.Ming-Image-0.2-Design-GGUF' was not found."
		});
	});
});

describe('lemonade options from an older Haruspex', () => {
	it('rewrites stale arguments and unloads the model before drawing with it', async () => {
		const data = (models as { data: Array<Record<string, unknown>> }).data.map((m) =>
			String(m.id).includes('Ming')
				? { ...m, recipe_options: { sdcpp_args: '--tokenizer /t.json --backend te=cpu' } }
				: m
		);
		vi.mocked(invoke)
			.mockReset()
			.mockImplementation(
				invokeRouter({
					lemonade_catalogue: catalogue,
					lemonade_sdcpp_args: '--tokenizer /t.json --diffusion-fa --vae-tiling',
					lemonade_json: httpRouter({
						'GET /api/v1/health': health,
						'GET /api/v1/system-info': systemInfo,
						'GET /api/v1/models?show_all=true': { data },
						'POST /api/v1/models/user.Ming-Image-0.2-Design-GGUF/options': {},
						'POST /api/v1/unload': {},
						'POST /api/v1/images/generations': { data: [{ b64_json: 'AQID' }] }
					})
				})
			);
		await lemonadeBackend.generate({ prompt: 'a coin', width: 512, height: 512, seed: 1 });
		const paths = httpCalls(vi.mocked(invoke), 'lemonade_json');
		const options = paths.find((c) => c.path.endsWith('/options'))!;
		expect(options.body).toEqual({ sdcpp_args: '--tokenizer /t.json --diffusion-fa --vae-tiling' });
		// The recorded server has Ming loaded, so it is unloaded to take them.
		const order = paths.map((c) => c.path);
		expect(order.indexOf('/api/v1/unload')).toBeGreaterThan(order.indexOf(options.path));
		expect(order.indexOf('/api/v1/images/generations')).toBeGreaterThan(
			order.indexOf('/api/v1/unload')
		);
	});
});

describe('lemonade edits and upscaling', () => {
	/** The recorded model list, with Qwen installed with its vision weights and the upscaler. */
	const withEditing = {
		data: [
			...(models as { data: unknown[] }).data,
			{
				id: 'user.Qwen-Image-2.1-Turbo-GGUF',
				downloaded: true,
				checkpoints: { main: 'q:main.gguf', llm_vision: 'q:mmproj.gguf' }
			},
			{ id: 'RealESRGAN-x4plus', downloaded: true, checkpoints: { main: 'amd/r:x.pth' } }
		]
	};
	const use = (list: unknown) =>
		vi
			.mocked(invoke)
			.mockReset()
			.mockImplementation(
				invokeRouter({
					lemonade_catalogue: catalogue,
					image_read_rgb: () => new Uint8Array([1, 2, 3]).buffer,
					lemonade_upload: () => ({ data: [{ b64_json: 'BAUG' }] }),
					lemonade_json: httpRouter({
						'GET /api/v1/health': health,
						'GET /api/v1/system-info': systemInfo,
						'GET /api/v1/models?show_all=true': list,
						'POST /api/v1/images/upscale': { data: [{ b64_json: 'BwgJ' }] }
					})
				})
			);
	const edit = {
		prompt: 'make it night',
		width: 1024,
		height: 768,
		seed: 3,
		edit: { images: [{ name: 'car.png', hash: 'a'.repeat(64) }] }
	};

	it('says Qwen can edit only with its vision weights, and upscales once the upscaler is in', async () => {
		editEntry({ model: 'qwen21' });
		use(withEditing);
		expect(await lemonadeBackend.capabilities()).toMatchObject({
			edit: true,
			maxEditImages: 3,
			upscale: true
		});
		use(models);
		expect(await lemonadeBackend.capabilities()).toMatchObject({ edit: false, upscale: false });
	});

	it('edits through /api/v1/images/edits, the picture a file part from the cache', async () => {
		editEntry({ model: 'qwen21' });
		use(withEditing);
		const r = await lemonadeBackend.generate(edit);
		expect(Array.from(r.images[0].bytes)).toEqual([4, 5, 6]);
		const args = invokeArgs<Upload>(vi.mocked(invoke), 'lemonade_upload');
		expect(args.call.path).toBe('/api/v1/images/edits');
		expect(args.call.body).toMatchObject({
			model: 'user.Qwen-Image-2.1-Turbo-GGUF',
			size: '1024x768',
			n: '1'
		});
		expect(String(args.call.body.prompt)).toMatch(
			/^<sd_cpp_extra_args>\{"seed":3,.*<\/sd_cpp_extra_args> make it night$/
		);
		expect(args.files).toEqual([
			{ field: 'image[]', filename: 'car.png', hash: 'a'.repeat(64), cache: 'image', bytes: null }
		]);
	});

	it('sends the window around an edit’s mask, with no mask, and lays the answer back', async () => {
		editEntry({ model: 'qwen21' });
		use(withEditing);
		const mask = { name: 'mask.png', hash: 'b'.repeat(64) };
		const place = vi.fn(async () => new Uint8Array([9, 9]));
		frame.frameMaskedEdit.mockResolvedValueOnce({
			edit: { images: [{ name: 'car.png', bytes: [1, 2] }] },
			width: 768,
			height: 512,
			place
		});
		const r = await lemonadeBackend.generate({ ...edit, edit: { ...edit.edit!, mask } });
		expect(frame.frameMaskedEdit).toHaveBeenCalledWith({ ...edit.edit!, mask }, [1024, 768]);
		const args = invokeArgs<Upload>(vi.mocked(invoke), 'lemonade_upload', -1);
		expect(args.files.map((f) => f.field)).toEqual(['image[]']);
		expect(args.files[0]).toMatchObject({ filename: 'car.png', bytes: [1, 2] });
		expect(args.call.body).toMatchObject({ size: '768x512' });
		expect(place).toHaveBeenCalledWith(new Uint8Array([4, 5, 6]));
		expect(Array.from(r.images[0].bytes)).toEqual([9, 9]);
	});

	it('refuses an edit without the vision weights, pointing at Add editing', async () => {
		editEntry({ model: 'qwen21' });
		use(models);
		await expect(lemonadeBackend.generate(edit)).rejects.toMatchObject({
			kind: 'unconfigured',
			message: expect.stringContaining('Add editing')
		});
	});

	it('upscales with Lemonade’s Real-ESRGAN, sending the cached picture as RGB', async () => {
		use(withEditing);
		const out = await lemonadeBackend.upscale!({ name: 'a.png', hash: 'a'.repeat(64) });
		expect(Array.from(out)).toEqual([7, 8, 9]);
		const call = httpCalls(vi.mocked(invoke), 'lemonade_json').find(
			(c) => c.path === '/api/v1/images/upscale'
		)!;
		expect(call.body).toEqual({ model: 'RealESRGAN-x4plus', image: 'AQID' });
	});
});
