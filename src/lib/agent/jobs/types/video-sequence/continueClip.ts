/**
 * Continuing a clip from the last second of the one before, as the Generate
 * stage does it on a model that can: which kept clip a continuation goes on
 * from, what the server's refusals mean, and letting go of a kept clip once
 * it has been followed.
 */
import type { HeldSpeech } from '#lib/videogen/types.ts';
import type { GenerateItem } from '#lib/sequence/spec/plan.ts';
import { guessHeld } from '#lib/sequence/spec/continuePrompt.ts';
import type { GenerateDeps, GenerateRun } from '#lib/agent/jobs/types/video-sequence/generate.ts';

/**
 * How a clip joins the one before: `continue` from its last second, or
 * `lastFrame`, from a still of its last frame (and every clip that doesn't
 * continue another).
 */
export type JoinMode = 'continue' | 'lastFrame';

/** What the stage learnt about the server during the run. */
export interface RunState {
	/** The server refused to keep a clip: make the rest without keeping any. */
	keepRefused: boolean;
}

/** llama-toolchest's refusals of a continuation, which a last-frame start avoids. */
const CONTINUE_REFUSALS = new Set([
	'source_not_found',
	'source_not_ready',
	'source_not_kept',
	'source_mismatch',
	'input_not_supported',
	'backend_unavailable',
	'bad_value'
]);
/** Its refusals of a kept clip: a model or build that can't, or the format. */
const KEEP_REFUSALS = new Set(['input_not_supported', 'backend_unavailable', 'bad_value']);

const codeOf = (e: unknown): string | undefined => {
	const code = (e as { code?: unknown } | null)?.code;
	return typeof code === 'string' ? code : undefined;
};

/**
 * What to change so the server won't refuse the same way again: start from
 * the last frame, stop keeping clips, or null when the refusal is another kind.
 */
function refusalFix(
	e: unknown,
	mode: JoinMode,
	keepAsked: boolean,
	state: RunState
): 'lastFrame' | 'noKeep' | null {
	const code = codeOf(e);
	if (!code) return null;
	if (mode === 'continue' && CONTINUE_REFUSALS.has(code)) return 'lastFrame';
	if (!state.keepRefused && keepAsked && KEEP_REFUSALS.has(code)) return 'noKeep';
	return null;
}

/**
 * Change the job so the server won't refuse it the same way again, or say
 * it can't: a continuation goes by last frame, a kept clip isn't kept.
 */
export function degrade(
	job: { mode: JoinMode; where: string },
	keepAsked: boolean,
	e: unknown,
	state: RunState,
	deps: Pick<GenerateDeps, 'status'>
): boolean {
	const fix = refusalFix(e, job.mode, keepAsked, state);
	if (fix === 'lastFrame') {
		job.mode = 'lastFrame';
		deps.status(`${job.where} — the server can't continue it; starting from its last frame`);
	} else if (fix === 'noKeep') {
		state.keepRefused = true;
		deps.status(`${job.where} — the server can't keep clips; chaining by last frame`);
	}
	return fix !== null;
}

/** Let go of clip `id`'s kept latent on the server, if it has one. */
export async function release(run: GenerateRun, id: string, deps: GenerateDeps): Promise<void> {
	const kept = run.clips[id]?.kept;
	if (!kept) return;
	delete run.clips[id].kept;
	await deps.release?.(kept);
}

/** The source a continuation can go on from, or null to start from its last frame. */
export function sourceOf(
	item: GenerateItem,
	run: GenerateRun,
	state: RunState
): { jobId: string; held: HeldSpeech } | null {
	if (!item.continues || state.keepRefused) return null;
	const was = run.clips[item.continues.id];
	if (was?.status !== 'done' || !was.kept) return null;
	const from = run.plan.items.find((i) => i.id === item.continues!.id);
	const held =
		was.held ??
		guessHeld({ prompt: from?.kind === 'generate' ? from.prompt : '', hasAudio: !!was.hasAudio });
	return { jobId: was.kept.id, held };
}
