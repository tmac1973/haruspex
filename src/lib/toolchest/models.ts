/**
 * What a llama-toolchest server can generate, from its `/v1/models`: every
 * generation instance it runs is listed beside the chat models, with
 * `meta.kind` saying image, music, video, sound, 3d or rig (or an image or video upscaler),
 * `meta.state` whether it can take
 * a request now, and `meta.api` which routes this build has (`images.jobs`
 * and so on). Shared by the image, music and video backends.
 */

import { getApiKeyValue } from '#lib/stores/settings.ts';
import type { AudioCredit } from '#lib/ipc/gen/AudioCredit.ts';
import { apiKeysReady } from '#lib/stores/apiKeySecrets.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { apiKeyRef } from '#lib/utils/apiKeyRef.ts';
import { BACKEND_TIMEOUT_MS } from '#lib/utils/backendCall.ts';

export type GenerationKind = 'image' | 'music' | 'video' | 'sound' | '3d' | 'rig';

/**
 * What `/v1/models` lists: the kinds above, and upscalers: `upscale` for
 * pictures, which serves the image backend, and `vupscale` for clips, which
 * serves the video backend.
 */
export type ListedKind = GenerationKind | 'upscale' | 'vupscale';

/** What a request names, and what Settings shows about it. */
export interface ToolchestInstance {
	/** The instance id: what a request's `model` names. */
	id: string;
	modelSet: string;
	/** The catalogue recipe it runs; empty for a set the user put together. */
	recipe: string;
	capabilities: string[];
	/** `running` takes requests; anything else waits on the user in toolchest. */
	state: string;
	/** Routes this build has for it: `images.jobs`, `music.jobs`, … */
	api: string[];
	/** A music model's `task_type`s; empty from a build that lists none. */
	tasks: string[];
	/** How many pictures one edit takes; null when the build doesn't say. */
	maxEditImages: number | null;
	/** How many times larger an upscaler makes a picture; null when the set doesn't say. */
	scale: number | null;
	/** A video instance's defaults and limits; null for any other kind. */
	video: VideoLimits | null;
	/** A video upscaler's limits; null for any other kind. */
	vupscale: VupscaleLimits | null;
	licence: string;
	/** Null when the recipe isn't one whose licence Haruspex knows. */
	commercialUse: boolean | null;
	/**
	 * The credit the model's licence asks to show where its output plays
	 * (ACE Music's link to acemusic.ai); absent when it asks for none.
	 */
	attribution?: AudioCredit | null;
	/** What a music instance says it takes; null for any other kind. */
	music?: MusicMeta | null;
	/** What a sound instance says it makes; null for any other kind. */
	sound?: SoundMeta | null;
	/** What a 3D or rigging instance says it makes; null for any other kind. */
	model3d?: Model3dMeta | null;
}

/** What a 3D or rigging instance says about itself; null where it doesn't. */
export interface Model3dMeta {
	/** The highest resolution a 3D instance works at (`meta.max_resolution`). */
	maxResolution: number | null;
	/** The bone names a rigging instance gives (`meta.bone_names`). */
	boneNames: string[] | null;
}

/** What a sound-effect instance says about itself; null where it doesn't. */
export interface SoundMeta {
	/** The longest sound, in seconds (`meta.duration.max`). */
	maxSeconds: number | null;
	/** The most takes one job makes (`meta.max_takes`). */
	maxTakes: number | null;
}

/**
 * What a music instance says about itself (llama-toolchest#969). Each is
 * null from a build that doesn't say, so a missing field reads as "older
 * toolchest", not "no".
 */
export interface MusicMeta {
	/** It takes an uploaded song: a source to work on, or a style reference. */
	uploads: boolean | null;
	/** Its `cover` takes an ABC score, and it keeps one per job. */
	score: boolean | null;
	/** The longest song it makes, in seconds. */
	maxSeconds: number | null;
	/** The most one request (score, lyrics and caption) may hold. */
	maxRequestBytes: number | null;
}

/** What a video instance makes by default, and the most it can. */
export interface VideoLimits {
	defaultFps: number;
	defaultFrames: number;
	/** `WxH`. */
	defaultSize: string;
	/** Absent when the model set names no limit. */
	maxFrames: number | null;
	maxSize: string | null;
	/**
	 * Frames × width × height the instance was measured for: its GPU memory
	 * covers no more. Null from a build that doesn't say.
	 */
	maxPixelFrames: number | null;
	/**
	 * The one frame rate the instance makes, when it can make no other
	 * (Wan2.2 S2V: 16). Null when it follows the request.
	 */
	fixedFps: number | null;
	/**
	 * How the instance continues a clip from its last second (`meta.video.continue`);
	 * absent when the build lists no such block.
	 */
	continue?: VideoContinue;
}

/**
 * A clip continued from the end of a kept one holds its last `overlapFrames`
 * (`1 + overlapStep × k`), picture and sound together. LTX-2.5 on a
 * stable-diffusion.cpp build with DGL, for now.
 */
export interface VideoContinue {
	overlapFrames: number;
	overlapStep: number;
}

/**
 * What a video upscaler takes (`meta.vupscale`). A clip larger than the one
 * it was measured with is refused, each of width, height and frames on its
 * own; so is one past stable-diffusion.cpp's decoded-frame limit.
 */
export interface VupscaleLimits {
	scale: number;
	/** `relayvsr` or `seedvr2`. */
	script: string;
	/** 3 × width × height × frames may be no more than this. */
	maxDecodedBytes: number;
	/** The measured clip, before scaling; null before a measurement. */
	measuredWidth: number | null;
	measuredHeight: number | null;
	measuredFrames: number | null;
}

/** The two families Haruspex knows, by toolchest recipe, as `image_models.rs` has them. */
const KNOWN: { match: RegExp; family: 'ming' | 'qwen21'; licence: string; commercial: boolean }[] =
	[
		{
			match: /^ming-image/,
			family: 'ming',
			licence: 'MIT — commercial use allowed.',
			commercial: true
		},
		{
			match: /^qwen-image-2(\.)?1/,
			family: 'qwen21',
			licence: 'Qwen Research License — research and evaluation only.',
			commercial: false
		}
	];

/** The catalogue family a recipe is, or null for one Haruspex doesn't know. */
export function familyOfRecipe(recipe: string): 'ming' | 'qwen21' | null {
	return KNOWN.find((k) => k.match.test(recipe))?.family ?? null;
}

type Json = Record<string, unknown>;
const obj = (v: unknown): Json => (v && typeof v === 'object' ? (v as Json) : {});
const str = (v: unknown): string => (typeof v === 'string' ? v : '');
const strings = (v: unknown): string[] =>
	Array.isArray(v) ? v.filter((s): s is string => typeof s === 'string') : [];
const num = (v: unknown): number | null =>
	typeof v === 'number' && Number.isFinite(v) && v > 0 ? v : null;

/** A model's `meta.attribution`, kept only with an `https` link. */
export function attributionOf(v: unknown): AudioCredit | null {
	const o = obj(v);
	const text = str(o.text).trim();
	const url = str(o.url).trim();
	return text && url.startsWith('https://') ? { text, url } : null;
}

function videoLimits(v: unknown): VideoLimits | null {
	const o = obj(v);
	if (!Object.keys(o).length) return null;
	return {
		defaultFps: num(o.default_fps) ?? 24,
		defaultFrames: num(o.default_frames) ?? 33,
		defaultSize: str(o.default_size) || '832x480',
		maxFrames: num(o.max_frames),
		maxSize: str(o.max_size) || null,
		maxPixelFrames: num(o.measured_pixel_frames),
		fixedFps: num(o.fixed_fps),
		...continueOf(o.continue)
	};
}

/** `meta.video.continue`, when it makes AVI (the only format a continued clip comes in). */
function continueOf(v: unknown): { continue?: VideoContinue } {
	const o = obj(v);
	const formats = Array.isArray(o.formats) ? strings(o.formats) : ['avi'];
	if (!Object.keys(o).length || !formats.includes('avi')) return {};
	const overlapFrames = num(o.overlap_frames) ?? 25;
	const overlapStep = num(o.overlap_step) ?? 8;
	if (overlapFrames < 1 || overlapStep < 1 || (overlapFrames - 1) % overlapStep !== 0) return {};
	return { continue: { overlapFrames, overlapStep } };
}

/** stable-diffusion.cpp's limit on a clip's decoded frames, when a build doesn't say. */
const MAX_DECODED_BYTES = 256 * 1024 * 1024;

function vupscaleLimits(v: unknown, scale: number | null): VupscaleLimits {
	const o = obj(v);
	const [w, h] = str(o.measured_size)
		.split('x')
		.map((n) => num(Number(n)));
	return {
		scale: num(o.scale) ?? scale ?? 2,
		script: str(o.script),
		maxDecodedBytes: num(o.max_decoded_bytes) ?? MAX_DECODED_BYTES,
		measuredWidth: w ?? null,
		measuredHeight: h ?? null,
		measuredFrames: num(o.measured_frames)
	};
}

function musicMeta(meta: Record<string, unknown>): MusicMeta {
	const bool = (v: unknown) => (typeof v === 'boolean' ? v : null);
	return {
		uploads: bool(meta.uploads),
		score: bool(meta.score),
		maxSeconds: num(meta.max_duration),
		maxRequestBytes: num(meta.max_request_bytes)
	};
}

function soundMeta(meta: Record<string, unknown>): SoundMeta {
	return { maxSeconds: num(obj(meta.duration).max), maxTakes: num(meta.max_takes) };
}

function model3dMeta(meta: Record<string, unknown>): Model3dMeta {
	const names = strings(meta.bone_names);
	return { maxResolution: num(meta.max_resolution), boneNames: names.length ? names : null };
}

/** Builds before `meta.api` existed had these routes and no others. */
const OLD_API: Record<ListedKind, string[]> = {
	image: ['images.sync'],
	music: ['music.jobs'],
	video: ['video.jobs'],
	sound: ['sound.jobs'],
	// These came after `meta.api`, so a build always lists their route.
	'3d': [],
	rig: [],
	upscale: [],
	vupscale: []
};

/** A toolchest's generation instances of one kind, in the order it lists them. */
export function parseGenerationModels(json: unknown, kind: ListedKind): ToolchestInstance[] {
	const data = obj(json).data;
	if (!Array.isArray(data)) return [];
	return data
		.map(obj)
		.filter((m) => m.owned_by === 'llama-toolchest' && obj(m.meta).kind === kind)
		.map((m) => {
			const meta = obj(m.meta);
			const recipe = str(meta.recipe);
			const known = KNOWN.find((k) => k.match.test(recipe));
			return {
				id: str(m.id),
				modelSet: str(meta.model_set),
				recipe,
				capabilities: strings(meta.capabilities),
				state: str(meta.state) || 'unknown',
				api: Array.isArray(meta.api) ? strings(meta.api) : OLD_API[kind],
				tasks: strings(meta.tasks),
				maxEditImages: num(meta.max_edit_images),
				scale: num(meta.scale),
				video: kind === 'video' ? videoLimits(meta.video) : null,
				vupscale: kind === 'vupscale' ? vupscaleLimits(meta.vupscale, num(meta.scale)) : null,
				licence: known?.licence ?? 'unknown',
				commercialUse: known ? known.commercial : null,
				attribution: attributionOf(meta.attribution),
				music: kind === 'music' ? musicMeta(meta) : null,
				sound: kind === 'sound' ? soundMeta(meta) : null,
				model3d: kind === '3d' || kind === 'rig' ? model3dMeta(meta) : null
			};
		})
		.filter((i) => i.id !== '');
}

/**
 * A saved key's value, read from the key store; empty for none. In a browser,
 * a reference the computer Haruspex runs on swaps for the value
 * (`#lib/utils/apiKeyRef.ts`).
 */
export async function toolchestKeyFor(apiKeyId: string | null): Promise<string> {
	if (!apiKeyId) return '';
	if (!isTauriRuntime()) return apiKeyRef(apiKeyId);
	await apiKeysReady();
	return getApiKeyValue(apiKeyId) ?? '';
}

/**
 * A call for `comfy.rs`'s client, through `toolchest_json` or `toolchest_bytes`:
 * Rust's `ComfyCall`, with `timeout_ms` as the number `invoke` sends.
 */
export interface ToolchestCall {
	base_url: string;
	api_key: string;
	method: 'GET' | 'POST' | 'DELETE';
	path: string;
	body: unknown;
	timeout_ms: number;
	id: string | null;
}

export function toolchestCall(
	baseUrl: string,
	apiKey: string,
	method: 'GET' | 'POST' | 'DELETE',
	path: string,
	body?: unknown,
	timeoutMs = BACKEND_TIMEOUT_MS,
	id?: string
): ToolchestCall {
	return {
		base_url: baseUrl,
		api_key: apiKey,
		method,
		path,
		body: body ?? null,
		timeout_ms: timeoutMs,
		id: id ?? null
	};
}
