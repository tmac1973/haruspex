/**
 * What the image, music and video backends do the same way on a
 * llama-toolchest server: read an entry's address, key and chosen instance,
 * list the server's instances of their kind, check the chosen one is
 * running, answer Settings' Probe, and settle a job once `followJob` has it
 * ended. Each kind differs only in the words it uses; what it sends and
 * reads stays in its own backend.
 *
 * Errors are {@link ToolchestError}s, which each backend turns into its own
 * error type as it does for the client's.
 */

import { invoke } from '@tauri-apps/api/core';
import type { ModelOption, ProbeResult } from '#lib/image/backend.ts';
import type { StoredAudio } from '#lib/ipc/gen/StoredAudio.ts';
import type { AudioCredit } from '#lib/ipc/gen/AudioCredit.ts';
import { errMessage } from '#lib/utils/error.ts';
import {
	parseGenerationModels,
	toolchestKeyFor,
	type GenerationKind,
	type ToolchestInstance
} from '#lib/toolchest/models.ts';
import {
	MODELS_ROUTE,
	ToolchestError,
	toolchestJson,
	type ToolchestConfig
} from '#lib/toolchest/client.ts';
import { hostOf } from '#lib/utils/http.ts';
import type { JobLike } from '#lib/toolchest/jobs.ts';

/** The section that sets each kind. */
const SECTIONS: Record<GenerationKind, string> = {
	image: 'Settings → Image generation',
	music: 'Settings → Music generation',
	video: 'Settings → Video generation',
	sound: 'Settings → Sound effects',
	'3d': 'Settings → 3D generation',
	rig: 'Settings → 3D generation'
};

/** What a model of each kind is called, where its name is no word for it. */
export function kindNoun(kind: GenerationKind): string {
	if (kind === '3d') return '3D';
	return kind === 'rig' ? 'rigging' : kind;
}

/** The upscalers each kind uses, and the route a build lists for them. */
const UPSCALERS: Record<GenerationKind, { kind: 'upscale' | 'vupscale'; api: string } | null> = {
	image: { kind: 'upscale', api: 'images.upscale' },
	video: { kind: 'vupscale', api: 'video.upscale.jobs' },
	music: null,
	sound: null,
	'3d': null,
	rig: null
};

/** The `/v1/models` route every toolchest build serves. */
export { MODELS_ROUTE };

/**
 * States an instance can make nothing in. Any other, `stopped` included, is
 * worth calling: toolchest starts an enabled instance when a request names it.
 */
const UNUSABLE = new Set(['failed', 'error', 'disabled']);

/** Whether a request may name this instance. */
export function usable(i: ToolchestInstance): boolean {
	return !UNUSABLE.has(i.state);
}

/** A model's line in a dropdown. */
export function instanceLabel(i: ToolchestInstance): string {
	return i.state === 'running' ? i.id : `${i.id} — ${i.state}`;
}

/** The dropdown's options: the server's, plus the saved one if it is not among them. */
export function withSavedModel(current: string, models: ModelOption[]): ModelOption[] {
	const id = current.trim();
	if (!id || models.some((m) => m.name === id)) return models;
	const why = models.length > 0 ? 'not on the server' : 'probe to check';
	return [{ name: id, label: `${id} — ${why}` }, ...models];
}

/**
 * A finished job's ended state, or why there is nothing to keep. Called with
 * what `followJob` returned.
 */
export function settleJob<J extends JobLike & { error: string | null }>(job: J): J {
	if (job.status === 'cancelled') throw new ToolchestError('cancelled', 'Cancelled.');
	if (job.status === 'failed') {
		throw new ToolchestError('rejected', `llama-toolchest: ${job.error ?? 'the job failed'}`);
	}
	return job;
}

/**
 * Download a finished job's file straight into the audio cache, which keeps
 * songs and clips alike: toolchest deletes them after a day.
 */
export function storeJobFile(
	cfg: ToolchestConfig,
	path: string,
	mimeHint: string,
	keep: {
		title?: string;
		conversationId?: string;
		codeSessionId?: string;
		/** The model's credit, kept with the song for its players. */
		credit?: AudioCredit | null;
		/** Where the job's ABC score is, relative to the server; kept with the song. */
		scorePath?: string | null;
		/** The job left on the server for a retake; kept with the song. */
		job?: { model: string; id: string } | null;
	}
): Promise<StoredAudio> {
	const base = cfg.baseUrl.replace(/\/+$/, '');
	return invoke<StoredAudio>('audio_store_url', {
		url: `${base}${path}`,
		apiKey: cfg.apiKey || null,
		mimeHint,
		title: keep.title || null,
		conversationId: keep.conversationId ?? null,
		codeSessionId: keep.codeSessionId ?? null,
		credit: keep.credit ?? null,
		...(keep.scorePath ? { scoreUrl: `${base}${keep.scorePath}` } : {}),
		...(keep.job ? { job: { server: base, ...keep.job } } : {})
	});
}

/** Where a toolchest view finds its server, key and chosen instance, read on every call. */
export interface ToolchestSource {
	baseUrl: string;
	keyId: string | null;
	modelId: string;
}

/**
 * One kind's view of a toolchest server that `source` names; see the top of
 * this file. Each view keeps what it last saw, so two views of two servers,
 * or two instances on one, never mix theirs up.
 */
export function toolchestServer(kind: GenerationKind, source: () => ToolchestSource) {
	const section = SECTIONS[kind];
	/** What a probe or a generation last saw, for the sync questions asked after. */
	let lastInstances: ToolchestInstance[] = [];
	/**
	 * The server's upscalers, from the same read: picture upscalers for the
	 * image kind, video upscalers for the video kind, none for music.
	 */
	let lastUpscalers: ToolchestInstance[] = [];
	const upscaler = UPSCALERS[kind];

	/** The server and key. */
	async function config(): Promise<ToolchestConfig> {
		const s = source();
		return { baseUrl: s.baseUrl.trim(), apiKey: await toolchestKeyFor(s.keyId) };
	}

	/** The section's server and key as a job handle names them, whatever it says now. */
	async function configFor(baseUrl: string, keyId: string | null | undefined) {
		return { baseUrl, apiKey: await toolchestKeyFor(keyId || null) };
	}

	/** The id of the named key, for a job handle. */
	function keyId(): string {
		return source().keyId ?? '';
	}

	function chosenId(): string {
		return source().modelId.trim();
	}

	/** The server's instances of this kind, remembered for {@link seen}. */
	async function instances(
		cfg: ToolchestConfig,
		signal?: AbortSignal
	): Promise<ToolchestInstance[]> {
		const json = await toolchestJson(cfg, { path: MODELS_ROUTE }, signal);
		lastInstances = parseGenerationModels(json, kind);
		if (upscaler) lastUpscalers = parseGenerationModels(json, upscaler.kind);
		return lastInstances;
	}

	/**
	 * The upscalers the last read saw that a request may name. Toolchest runs
	 * one as a set of its own, beside the image or video instances.
	 */
	function upscalers(): ToolchestInstance[] {
		return lastUpscalers.filter((i) => usable(i) && !!upscaler && i.api.includes(upscaler.api));
	}

	/** Every instance the last probe or generation saw. */
	function seen(): ToolchestInstance[] {
		return lastInstances;
	}

	/** The chosen instance as last seen, without asking the server. */
	function chosen(): ToolchestInstance | undefined {
		const id = chosenId();
		return lastInstances.find((i) => i.id === id);
	}

	/**
	 * The chosen instance (or the one `wanted` names, on the same server),
	 * running, or why it can't make anything now.
	 */
	async function readyInstance(
		cfg: ToolchestConfig,
		signal?: AbortSignal,
		wanted?: string
	): Promise<ToolchestInstance> {
		if (!cfg.baseUrl) {
			throw new ToolchestError('unconfigured', `No llama-toolchest server is set — ${section}.`);
		}
		const id = wanted?.trim() || chosenId();
		if (!id)
			throw new ToolchestError(
				'unconfigured',
				`No ${kindNoun(kind)} model is chosen — ${section}.`
			);
		const instance = (await instances(cfg, signal)).find((i) => i.id === id);
		if (!instance) {
			throw new ToolchestError(
				'unconfigured',
				`${id} is not on ${hostOf(cfg.baseUrl)} any more — ${section}.`
			);
		}
		if (!usable(instance)) {
			throw new ToolchestError(
				'unconfigured',
				`${id} is ${instance.state} — check it in llama-toolchest.`
			);
		}
		return instance;
	}

	/**
	 * Settings' Probe: reachable, with the key, and the chosen instance
	 * running. `how` adds a word on how the chosen one will be driven.
	 */
	async function probe(how?: (chosen: ToolchestInstance) => string): Promise<ProbeResult> {
		return probeServer(kind, await config(), instances, chosenId(), how);
	}

	return {
		config,
		configFor,
		keyId,
		chosenId,
		instances,
		seen,
		chosen,
		upscalers,
		readyInstance,
		probe
	};
}

async function probeServer(
	kind: GenerationKind,
	cfg: ToolchestConfig,
	instances: (cfg: ToolchestConfig) => Promise<ToolchestInstance[]>,
	chosenId: string,
	how?: (chosen: ToolchestInstance) => string
): Promise<ProbeResult> {
	const section = SECTIONS[kind];
	if (!cfg.baseUrl) return { ok: false, detail: `No server address — ${section}.` };
	const host = hostOf(cfg.baseUrl);
	let all: ToolchestInstance[];
	try {
		all = await instances(cfg);
	} catch (e) {
		if (e instanceof ToolchestError && e.status === 401) {
			return { ok: false, detail: 'Wrong or missing API key.' };
		}
		if (e instanceof ToolchestError && e.kind === 'unreachable') {
			return { ok: false, detail: `Can't reach ${host}.` };
		}
		return { ok: false, detail: errMessage(e) };
	}
	const models = all.map((i) => ({ name: i.id, label: instanceLabel(i) }));
	if (all.length === 0) {
		return {
			ok: false,
			detail: `${host} has no ${kindNoun(kind)} models. Add one in llama-toolchest.`,
			models
		};
	}
	const pick = all.find((i) => i.id === chosenId);
	if (!pick) {
		// A saved model the server no longer runs, or one of another kind.
		const detail = chosenId
			? `${host} has no ${kindNoun(kind)} model called ${chosenId} — ${section}.`
			: `No model is chosen — ${section}.`;
		return { ok: false, detail, models };
	}
	if (!usable(pick)) {
		return {
			ok: false,
			detail: `${pick.id} is ${pick.state} — check it in llama-toolchest.`,
			models
		};
	}
	const extra = how ? `, ${how(pick)}` : '';
	const waking = pick.state === 'running' ? '' : ` (${pick.state}: it starts when used)`;
	return { ok: true, detail: `Connected — ${pick.id} on ${host}${waking}${extra}.`, models };
}
