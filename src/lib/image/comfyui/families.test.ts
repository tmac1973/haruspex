import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import {
	familyOf,
	pickCompanion,
	resolveCompanions,
	hasModel,
	mingVersion,
	sameRelease
} from './families';

// The browser path: the real module, so isTauri() is false (vitest.setup.ts mocks it).
vi.unmock('@tauri-apps/api/core');

describe('familyOf', () => {
	it('recognises the DiT families by the filenames they ship under', () => {
		expect(familyOf('ming_image_0.1_design_int8_convrot.safetensors')).toBe('ming');
		expect(familyOf('Ming-Image-0.1-Design-Q4.gguf')).toBe('ming');
		expect(familyOf('qwen_image_2.1_int8_convrot.safetensors')).toBe('qwen21');
		expect(familyOf('Qwen-Image-2.1-Q4_K_M.gguf')).toBe('qwen21');
		expect(familyOf('qwen_image_2.1_turbo_int8_convrot.safetensors')).toBe('qwen21_turbo');
		expect(familyOf('qwen-image-2.1-turbo-Q4_K_M.gguf')).toBe('qwen21_turbo');
		expect(familyOf('flux-2-klein-4b-fp8.safetensors')).toBe('flux2_klein');
		expect(familyOf('flux-2-klein-4b.safetensors')).toBe('flux2_klein');
		expect(familyOf('qwen_image_edit_2511_int8_convrot.safetensors')).toBe('qwen_edit_2511');
		expect(familyOf('Qwen-Image-Edit-2511-Q4_K_M.gguf')).toBe('qwen_edit_2511');
	});

	it('leaves klein base and 9B out: other steps, and 9B is non-commercial', () => {
		expect(familyOf('flux-2-klein-base-4b.safetensors')).toBe('sd');
		expect(familyOf('flux-2-klein-9b-fp8.safetensors')).toBe('sd');
	});

	it('treats anything else as an SD checkpoint, so old settings keep working', () => {
		expect(familyOf('sd_xl_base_1.0.safetensors')).toBe('sd');
		expect(familyOf('')).toBe('sd');
		// The earlier Qwen-Image is not 2.1 and has no alpha.
		expect(familyOf('qwen_image_2512_fp8.safetensors')).toBe('sd');
	});
});

describe('pickCompanion', () => {
	const encoders = [
		'clip_l.safetensors',
		'ming_image_0.1_ling_mini_2.0_bf16.safetensors',
		'ming_image_0.1_ling_mini_2.0_int8_convrot.safetensors',
		'ming_image_0.1_ling_mini_2.0_layer_int8_convrot.safetensors',
		'ming_image_0.1_ling_mini_2.0_w4a8.safetensors'
	];

	it('takes the best match by preference, not by list order', () => {
		expect(pickCompanion(encoders, [/^ming_image.*ling.*w4a8/, /^ming_image.*ling/])).toBe(
			'ming_image_0.1_ling_mini_2.0_w4a8.safetensors'
		);
	});

	it('falls through the preferences', () => {
		const noW4 = encoders.filter((e) => !e.includes('w4a8'));
		expect(pickCompanion(noW4, [/^ming_image.*ling.*w4a8/, /^ming_image.*ling.*int8/])).toBe(
			'ming_image_0.1_ling_mini_2.0_int8_convrot.safetensors'
		);
	});

	it('never picks the layer-decomposition encoder or a prompt rewriter', () => {
		// Same prefix, different model.
		expect(
			pickCompanion(
				['ming_image_0.1_ling_mini_2.0_layer_int8_convrot.safetensors'],
				[/^ming_image/]
			)
		).toBeNull();
		expect(
			pickCompanion(
				['qwen3vl_8b_pe_t2i.safetensors', 'qwen3vl_8b_int8.safetensors'],
				[/^qwen3vl_8b/]
			)
		).toBe('qwen3vl_8b_int8.safetensors');
	});

	it('returns null when nothing matches', () => {
		expect(pickCompanion(['clip_l.safetensors'], [/^ming/])).toBeNull();
	});
});

describe('resolveCompanions', () => {
	let lists: Record<string, string[]>;
	beforeEach(() => {
		lists = {
			CLIPLoader: ['ming_image_0.1_ling_mini_2.0_w4a8.safetensors'],
			VAELoader: ['ae.safetensors', 'ming_image_vae_bf16.safetensors']
		};
		vi.stubGlobal(
			'fetch',
			vi.fn(async (url: string) => {
				const cls = url.split('/object_info/')[1];
				const input =
					cls === 'CLIPLoader' ? 'clip_name' : cls === 'UNETLoader' ? 'unet_name' : 'vae_name';
				return {
					ok: true,
					status: 200,
					json: async () => ({ [cls]: { input: { required: { [input]: [lists[cls]] } } } }),
					text: async () =>
						JSON.stringify({ [cls]: { input: { required: { [input]: [lists[cls]] } } } })
				} as Response;
			})
		);
	});
	afterEach(() => vi.unstubAllGlobals());

	const cfg = { baseUrl: 'http://box:8188', apiKey: '' };

	it("finds both files in the server's own lists", async () => {
		expect(await resolveCompanions(cfg, 'ming')).toEqual({
			textEncoder: 'ming_image_0.1_ling_mini_2.0_w4a8.safetensors',
			vae: 'ming_image_vae_bf16.safetensors'
		});
	});

	it('names the missing file rather than submitting a graph the server refuses', async () => {
		lists.VAELoader = ['ae.safetensors'];
		await expect(resolveCompanions(cfg, 'ming')).rejects.toMatchObject({
			kind: 'unconfigured',
			message: expect.stringMatching(/Ming-Image VAE.*Settings → Image generation → Install/)
		});
	});

	it("pairs a Ming model with its own release's text encoder", async () => {
		lists.CLIPLoader = [
			'ming_image_0.1_ling_mini_2.0_w4a8.safetensors',
			'ming_image_0.2_ling_mini_2.0_w4a8.safetensors'
		];
		const pick = async (model?: string) =>
			(await resolveCompanions(cfg, 'ming', model)).textEncoder;
		expect(await pick('ming_image_0.2_design_int8_convrot.safetensors')).toBe(
			'ming_image_0.2_ling_mini_2.0_w4a8.safetensors'
		);
		expect(await pick('ming_image_0.1_design_int8_convrot.safetensors')).toBe(
			'ming_image_0.1_ling_mini_2.0_w4a8.safetensors'
		);
		// A model under a name of the user's takes the best of any release.
		expect(await pick('my_ming.safetensors')).toBe('ming_image_0.1_ling_mini_2.0_w4a8.safetensors');
	});

	it("refuses 0.1's encoder for 0.2's model, naming the release", async () => {
		await expect(
			resolveCompanions(cfg, 'ming', 'ming_image_0.2_design_int8_convrot.safetensors')
		).rejects.toMatchObject({
			kind: 'unconfigured',
			message: expect.stringMatching(/Ming-Image 0\.2 text encoder/)
		});
	});

	it('treats an empty list as having none, not as "would not say"', async () => {
		// A server with no models at all probed as "Connected".
		lists.UNETLoader = [];
		expect(await hasModel(cfg, 'ming', 'ming_image_0.1_design_int8_convrot.safetensors')).toBe(
			false
		);
	});
});

describe('mingVersion', () => {
	it('reads the release from every name the files ship under', () => {
		expect(mingVersion('ming_image_0.2_design_int8_convrot.safetensors')).toBe('0.2');
		expect(mingVersion('ming_image_0.2_ling_mini_2.0_w4a8.safetensors')).toBe('0.2');
		expect(mingVersion('ming/ming_image_0.1_design_bf16.safetensors')).toBe('0.1');
		expect(mingVersion('Ming-Image-0.2-Design-Q8_0.gguf')).toBe('0.2');
		expect(mingVersion('ming_image_vae_bf16.safetensors')).toBeNull();
		expect(sameRelease('ming_image_vae_bf16.safetensors', 'ming_image_0.2_design.gguf')).toBe(true);
		expect(sameRelease('qwen3vl_8b_int8.safetensors', undefined)).toBe(true);
	});
});
