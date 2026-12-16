/**
 * The bundled stable-diffusion.cpp backend.
 *
 * Unlike ComfyUI, which the user runs, this one is a process Haruspex owns:
 * `generate` starts it if it is not already up, and nothing starts at boot.
 * A user who never selects this backend never pays for it.
 *
 * The HTTP call goes through the Rust side rather than `fetch`, which is a
 * departure from the ComfyUI client and a deliberate one — see the comment on
 * `call` below.
 */

import { invoke } from '@tauri-apps/api/core';
import { rpc } from '#lib/ipc/rpc.ts';
import { errMessage } from '#lib/utils/error.ts';
import { randomSeed } from '#lib/utils/random.ts';
import type { ImageEngineStatus } from '#lib/ipc/gen/ImageEngineStatus.ts';
import { legacyBackend, registerImageBackendKind } from '#lib/image/registry.ts';
import { toImageResult } from '#lib/image/result.ts';
import type { ImageBackend, GenerateOptions } from '#lib/image/backend.ts';
import {
	ImageBackendError,
	type ImageBackendCapabilities,
	type ImageInput,
	type ImageModelEntry,
	type ImageRequest,
	type ImageResult
} from '#lib/image/types.ts';
import type { ImageModelInfo } from '#lib/ipc/gen/ImageModelInfo.ts';
import type { UpscalerInfo } from '#lib/ipc/gen/UpscalerInfo.ts';
import {
	base64Of,
	retryEmptyResult,
	seamSeed,
	tileTexture,
	transparentStart
} from '#lib/image/sdcpp.ts';
import {
	FAMILY_SAMPLER,
	FIXTURE,
	INPAINT_STRENGTH,
	ROUTES,
	buildRequest,
	declaredCapabilities,
	familyOfId,
	imagesFrom,
	fromBase64,
	type LocalFamily
} from '#lib/image/local/adapter.ts';

/** One generation, including the first one's weight load: the engine loads them on demand. */
const GENERATE_TIMEOUT_MS = 600_000;

async function engineStatus(): Promise<ImageEngineStatus> {
	return await rpc.image_engine_status();
}

/**
 * The catalogue entry this backend is configured to run.
 *
 * Catalogue only: each entry is a set of files with known roles and a known
 * licence. The hand-typed single-file path the SD catalogue allowed has no
 * meaning for a model that needs four files.
 */
/** The chosen model can edit with what is on disk (Qwen with its vision weights). */
async function canEdit(id: string): Promise<boolean> {
	const models = await invoke<ImageModelInfo[]>('image_models').catch(() => []);
	return models.some((m) => m.id === id && m.can_edit);
}

/** The upscaler is downloaded, so the engine starts with it. */
async function canUpscale(): Promise<boolean> {
	return invoke<UpscalerInfo>('image_upscaler')
		.then((u) => u.downloaded)
		.catch(() => false);
}

/** An edit's pictures as base64, or undefined for a drawing; throws when it can't edit. */
async function editReferences(
	req: ImageRequest,
	family: LocalFamily,
	id: string
): Promise<string[] | undefined> {
	if (!req.edit) return undefined;
	if (family !== 'qwen21' || !(await canEdit(id))) {
		throw new ImageBackendError(
			'unconfigured',
			'The bundled engine edits only with Qwen-Image 2.1 and its editing weights — ' +
				'Settings → Image generation → Add editing.'
		);
	}
	return Promise.all(req.edit.images.map(base64Of));
}

/**
 * Start the engine unless it is already serving the right weights.
 *
 * The Rust side is the authority on both questions — it is idempotent for the
 * same model and restarts for a different one — so this does not try to
 * decide, it just asks.
 */
/**
 * A start failure the user can act on, in words; null for the rest.
 *
 * The Rust error's `detail` is a fragment — for a missing engine it was just
 * "sd-server" — so each kind gets its own sentence and the next step.
 */
export function engineSetupMessage(kind: string | undefined, detail: string): string | null {
	switch (kind) {
		case 'NoModel':
			return 'No image model is configured — Settings → Image generation.';
		case 'ModelMissing':
			return `The image model is not on disk (${detail}) — download it again in Settings → Image generation.`;
		case 'SidecarMissing':
			return (
				`The bundled image engine is missing (${detail}). Reinstall Haruspex, or in a ` +
				'development checkout run ./scripts/fetch-sdcpp.sh.'
			);
		default:
			return null;
	}
}

async function ensureRunning(id: string): Promise<LocalFamily> {
	const family = familyOfId(id);
	if (!family) {
		throw new ImageBackendError(
			'unconfigured',
			'No image model is configured — Settings → Image generation.'
		);
	}
	try {
		await invoke('image_engine_start', { modelId: id });
		return family;
	} catch (e) {
		// The command returns a typed reason; the ones the user can act on are
		// configuration, the rest are the engine failing to come up.
		const kind = (e as { kind?: string })?.kind;
		const detail = (e as { detail?: string })?.detail ?? errMessage(e);
		const setUp = engineSetupMessage(kind, detail);
		if (setUp) throw new ImageBackendError('unconfigured', setUp);
		throw new ImageBackendError('unreachable', detail || 'The image engine did not start.');
	}
}

/**
 * One HTTP call to the engine, made from Rust.
 *
 * Through Rust, like the ComfyUI client: a webview `fetch` sends an `Origin`
 * header that a bare HTTP server has no reason to accept. Going through Rust
 * means no origin, no preflight, and no CORS configuration to get wrong.
 */
async function call(path: string, body: unknown, signal?: AbortSignal): Promise<unknown> {
	if (signal?.aborted) throw new ImageBackendError('cancelled', 'Generation cancelled.');
	try {
		const text = await retryEmptyResult(
			() =>
				invoke<string>('image_engine_request', {
					path,
					body: JSON.stringify(body),
					timeoutMs: GENERATE_TIMEOUT_MS
				}),
			signal
		);
		return JSON.parse(text);
	} catch (e) {
		if (signal?.aborted) throw new ImageBackendError('cancelled', 'Generation cancelled.');
		throw new ImageBackendError(
			'unreachable',
			`The image engine failed ${path} — ${errMessage(e)}`
		);
	}
}

/** The seam pass (`tileTexture`), as a masked img2img on this engine. */
async function tile(
	base: Uint8Array,
	req: ImageRequest & { sampler: { name: string; steps: number; cfg: number }; seed: number },
	signal?: AbortSignal
): Promise<Uint8Array> {
	return tileTexture(base, async (image, mask) => {
		const { route, body } = buildRequest({
			...req,
			seed: seamSeed(req.seed),
			repaint: { image, mask }
		});
		const repainted = imagesFrom(await call(route, body, signal));
		if (repainted.length === 0) {
			throw new ImageBackendError(
				'rejected',
				'The image engine returned no image for the seam pass.'
			);
		}
		return repainted[0];
	});
}

/**
 * The backend for one bundled-engine entry: its catalogue model. The engine is
 * one process, so two entries take turns, restarting it between them.
 */
function localFor(entry: ImageModelEntry): ImageBackend {
	const modelId = () => entry.model.trim();
	return {
		kind: 'local',

		async capabilities(): Promise<ImageBackendCapabilities> {
			const id = modelId();
			return declaredCapabilities(familyOfId(id), await canEdit(id), await canUpscale());
		},

		async probe() {
			const st = await engineStatus();
			if (!st.available) {
				return {
					ok: false,
					detail: 'No image engine is bundled for this platform.'
				};
			}
			const id = modelId();
			if (!familyOfId(id)) {
				return { ok: false, detail: 'No model is selected — Settings → Image generation.' };
			}
			if (st.status.type === 'Ready') {
				return { ok: true, detail: `Running, ${st.model ?? id}.` };
			}
			if (st.status.type === 'Error') {
				return { ok: false, detail: st.status.message ?? 'The engine reported an error.' };
			}
			// Not an error: the engine starts on demand, and saying so is more
			// useful than a red cross for a thing that has not been asked to run.
			return { ok: true, detail: `Ready to start (${FIXTURE.version}).` };
		},

		generate: (req, opts) => generateWith(entry, req, opts),
		upscale: (input, opts) => upscale(modelId(), input, opts)
	};
}

/** One picture from the bundled engine, started on `entry`'s model. */
async function generateWith(
	entry: ImageModelEntry,
	req: ImageRequest,
	opts: GenerateOptions = {}
): Promise<ImageResult> {
	const family = await ensureRunning(entry.model.trim());
	opts.onProgress?.({ phase: 'running' });

	const sampler = req.sampler ?? { ...FAMILY_SAMPLER[family] };
	const seamless = Boolean(req.seamless);
	const references = await editReferences(req, family, entry.model.trim());
	const repaint = req.inpaint
		? {
				image: await base64Of(req.inpaint.image),
				mask: await base64Of(req.inpaint.mask),
				strength: INPAINT_STRENGTH
			}
		: undefined;
	// An edit or inpaint draws from its pictures, so no clear start or RGBA phrase.
	const { prompt, clearStart } =
		references || repaint
			? { prompt: req.prompt, clearStart: undefined }
			: await transparentStart(family, req);
	// Picked here rather than left to the engine: sd-server's own pick is a
	// 64-bit number, which JSON.parse rounds past 2^53, so the seed it
	// reported was not the one that drew the picture (#1506).
	const seed = req.seed ?? randomSeed();
	const { route, body } = buildRequest({
		...req,
		seed,
		prompt,
		sampler,
		clearStart,
		references,
		repaint
	});
	const started = Date.now();
	const payload = await call(route, body, opts.signal);

	let images = imagesFrom(payload);
	if (images.length === 0) {
		throw new ImageBackendError('rejected', `The image engine returned no image from ${route}.`);
	}
	let seamFailed: string | undefined;
	if (seamless) {
		opts.onProgress?.({ phase: 'running', detail: 'Repainting the seams' });
		try {
			images = [await tile(images[0], { ...req, prompt, sampler, seed }, opts.signal)];
		} catch (e) {
			if (opts.signal?.aborted) throw e;
			// Keep the texture the engine did draw. Losing it over the seam
			// pass cost a run all nine of its textures.
			seamFailed = errMessage(e);
		}
	}

	return toImageResult(images, {
		backend: 'local',
		width: req.width,
		height: req.height,
		seed,
		model: entry.model.trim(),
		sampler,
		// Echoed as RESOLVED: this build takes LoRAs from a directory
		// rather than per request, so nothing was applied here and
		// saying otherwise would put a lie in the anchor recipe.
		loras: [],
		started,
		seamFailed
	});
}

/**
 * Real-ESRGAN ×4, run by the engine as a DGL job (`image_engine_upscale`,
 * which builds the script). The engine starts on the chosen model first, as
 * the server needs one configured, and restarts if the upscaler came after it.
 */
async function upscale(
	id: string,
	input: ImageInput,
	opts: GenerateOptions = {}
): Promise<Uint8Array> {
	if (!(await canUpscale())) {
		throw new ImageBackendError(
			'unconfigured',
			'The upscaler is not downloaded — Settings → Image generation → Bundled engine.'
		);
	}
	await ensureRunning(id);
	opts.onProgress?.({ phase: 'running', detail: 'Upscaling' });
	const image = await base64Of(input);
	if (opts.signal?.aborted) throw new ImageBackendError('cancelled', 'Upscale cancelled.');
	try {
		const b64 = await invoke<string>('image_engine_upscale', {
			image,
			timeoutMs: GENERATE_TIMEOUT_MS
		});
		return fromBase64(b64);
	} catch (e) {
		if (opts.signal?.aborted) throw new ImageBackendError('cancelled', 'Upscale cancelled.');
		throw new ImageBackendError('rejected', errMessage(e));
	}
}

export { ROUTES };
registerImageBackendKind('local', localFor);

/** The first bundled engine image model as a backend, read again on every call. */
export const localBackend = legacyBackend('local');
