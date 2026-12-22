/**
 * `edit_music`'s `retake`: keep the start of a song an ACE Music model made
 * and write the rest again. It starts from the song's job on the server that
 * made it, which the backend leaves there for the day llama-toolchest keeps
 * it (`audio_job`), so nothing is uploaded and the call goes to that server.
 */
import { rpc } from '#lib/ipc/rpc.ts';
import { getSettings } from '#lib/stores/settings.ts';
import { musicEntries } from '#lib/music/entries.ts';
import type { MusicModelEntry } from '#lib/music/types.ts';
import type { AudioJob } from '#lib/ipc/gen/AudioJob.ts';
import { parseMusicArgs, type MusicArgs } from '#lib/agent/tools/music-gen.ts';
import type { MusicSource } from '#lib/agent/tools/_musicSource.ts';
import { finiteOrUndefined } from '#lib/utils/coerce.ts';
import { roundTenth } from '#lib/music/seconds.ts';
import { trimUrl } from '#lib/utils/http.ts';

/** How long after a song is made its job can still be retaken: llama-toolchest keeps it a day. */
export const RETAKE_WITHIN_MS = 23.5 * 60 * 60 * 1000;

export const NO_JOB =
	'Only a song an ACE Music model made in the last day can be retaken. To change this one, use redo.';

const serverOf = (url: string) => trimUrl(url).toLowerCase();

/** The music model on the server that made the song: the same instance, else one that retakes. */
function entryFor(job: AudioJob): MusicModelEntry | null {
	const here = musicEntries().filter(
		(e) => e.backend === 'llama-toolchest' && serverOf(e.url) === serverOf(job.server)
	);
	return (
		here.find((e) => e.model === job.model) ??
		here.find((e) => !e.caps || e.caps.tasks.includes('retake')) ??
		null
	);
}

/**
 * The request for a retake of `source`, or why there can't be one. `now`
 * is for tests.
 */
export async function parseRetakeArgs(
	args: Record<string, unknown>,
	source: MusicSource,
	now = Date.now()
): Promise<MusicArgs | string> {
	if (!('hash' in source.input)) return NO_JOB;
	let job: AudioJob | null;
	try {
		job = await rpc.audio_job({ hash: source.input.hash });
	} catch {
		job = null;
	}
	if (!job) return NO_JOB;
	if (now - job.madeAt > RETAKE_WITHIN_MS) {
		return 'llama-toolchest keeps a song for a day, and this one is older, so it can no longer be retaken. Use redo instead.';
	}
	const entry = entryFor(job);
	if (!entry) {
		return `The model that made it, ${job.model}, is not in Settings → Music generation or is switched off.`;
	}
	const len = source.seconds;
	const keep = finiteOrUndefined(args.start_seconds);
	if (keep === undefined) return 'retake needs start_seconds: how much of the song to keep.';
	if (keep <= 0 || keep > len - 1) {
		return `start_seconds must be more than 0 and at least a second before the end (${roundTenth(len)} s).`;
	}
	// A retake keeps the source's caption, lyrics and length; the caption is only a placeholder.
	const base = parseMusicArgs(
		{ ...args, caption: 'retake', lyrics: undefined },
		getSettings().musicDefaultDurationSec
	);
	if (typeof base === 'string') return base;
	return {
		...base,
		model: entry.name,
		req: {
			...base.req,
			task: 'retake',
			sourceJob: job.id,
			retakeFrom: keep,
			durationSec: roundTenth(len)
		}
	};
}
