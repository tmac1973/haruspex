/**
 * A song made in the background: `generate_music` or `edit_music` with
 * `background: true`, and the answer both give, blocking or not.
 *
 * The tool settles everything a turn can (the arguments, the seed, the songs
 * it works from, where to save) and records a `music` task whose spec holds
 * the request as plain JSON: a song from the working folder is put in the
 * audio cache first, so the spec names it by hash. The main window's task
 * runner (`#lib/tasks/runner.svelte.ts`) makes it after the turn has ended,
 * and follows it again after a restart when the server still has the job.
 *
 * No tool registers here, so the runner and the notice text can import it.
 */
import { invoke } from '@tauri-apps/api/core';
import { errMessage } from '#lib/utils/error.ts';
import { toolResult, type ToolContext, type ToolExecOutput } from '#lib/agent/tools/types.ts';
import type { SaveTarget } from '#lib/agent/tools/_saveGenerated.ts';
import { saveFromCache } from '#lib/agent/tools/_cacheSave.ts';
import { detachedTarget } from '#lib/agent/tools/_helpers.ts';
import { musicBackendForEntry } from '#lib/music/index.ts';
import { musicEntryForHandle, musicServedBy } from '#lib/music/entries.ts';
import { fitLength, needOf, routeMusic } from '#lib/music/route.ts';
import { mimeFor } from '#lib/music/toolchest/adapter.ts';
import type {
	MusicInput,
	MusicJobHandle,
	MusicProgress,
	MusicRequest,
	MusicResult
} from '#lib/music/types.ts';
import { measureSong, type MeasureSong } from '#lib/agent/tools/_musicSource.ts';
import type { StoredAudio } from '#lib/ipc/gen/StoredAudio.ts';
import { taskOwner } from '#lib/tasks/notices.ts';
import { upsertTask } from '#lib/tasks/store.svelte.ts';
import type { BackgroundTask } from '#lib/tasks/types.ts';
import { musicAnswerText, songUrl, type MusicTaskResult } from '#lib/agent/tools/_musicAnswer.ts';
import { savedLineOf } from '#lib/agent/tools/_imageAnswer.ts';
export { musicAnswerText, songUrl, type MusicTaskResult };

/** A `music` task's spec. Every song in `request` is named by its audio-cache hash. */
export interface MusicTaskSpec {
	/** With its seed settled. */
	request: MusicRequest;
	/** What was changed on the way in ("Length set to 240 s"). */
	notes: string[];
	/** A folder target: the runner writes with no turn behind it. */
	save: SaveTarget | null;
	/** The music model the call named; the first that can, when none. */
	model?: string;
	conversationId: string | null;
	codeSessionId: string | null;
}

export interface MusicJobEnv {
	signal?: AbortSignal;
	onProgress?: (p: MusicProgress) => void;
	onHandle?: (handle: MusicJobHandle) => void;
}

/** How far short of the length asked a song may come out before the answer says so. */
export const SHORT_BY_SECONDS = 2;

/**
 * A song under this share of the length asked ended early: ACE Music now and
 * then writes a short score, and another seed usually gives the whole length.
 * Rust's `MUCH_SHORT_SHARE`.
 */
export const MUCH_SHORT_SHARE = 0.6;

/**
 * The note for a song shorter than asked, or null when it is near enough.
 * Far shorter, it suggests another seed. Rust's `short_note`.
 */
export function shortNote(seconds: number, askedSec: number): string | null {
	if (askedSec - seconds <= SHORT_BY_SECONDS) return null;
	const got = Math.round(seconds);
	const asked = Math.round(askedSec);
	return seconds < askedSec * MUCH_SHORT_SHARE
		? `It came out ${got} s long, far shorter than the ${asked} s asked for: the model ended ` +
				'the song early. Tell the user, and offer to make it again with another seed.'
		: `It came out ${got} s long, shorter than the ${asked} s asked for: tell the user.`;
}

/**
 * A finished song as it is: the length measured from the file Haruspex keeps,
 * in place of the one the server reported, and a note for the model when it
 * is short of what was asked. When the webview can't decode it, the server's
 * length stands: llama-toolchest reports the real one (with what was asked as
 * `planned_duration`).
 */
export async function measuredSong(
	made: MusicResult,
	askedSec: number,
	measure: MeasureSong = measureSong
): Promise<{ made: MusicResult; notes: string[] }> {
	const seconds = await invoke<ArrayBuffer>('audio_read_bytes', { hash: made.hash })
		.then(measure)
		.catch(() => null);
	const measured = seconds !== null && seconds > 0;
	const length = measured ? seconds : made.durationSec;
	const note = shortNote(length, askedSec);
	return {
		made: measured ? { ...made, durationSec: seconds } : made,
		notes: note ? [note] : []
	};
}

/** The answer's line for a save: written, or why not. */
export { savedLineOf };

/**
 * Write a cached song or clip where a folder target says; the line saying how
 * it went. `generate_video`'s job shares it.
 */
export async function saveCachedAudio(target: SaveTarget, hash: string): Promise<string> {
	if (target.mode !== 'chat') {
		return savedLineOf(target, `Could not write ${target.path}: there is no folder to save into.`);
	}
	try {
		// Copied in Rust: a video clip is past what a write from here may carry.
		await saveFromCache(
			{ kind: 'audio', hash },
			target.workdir,
			target.path,
			target.overwrite,
			target.scope ?? null
		);
		return savedLineOf(target, null);
	} catch (e) {
		return savedLineOf(target, `Could not write ${target.path}: ${errMessage(e)}`);
	}
}

/**
 * Make the song the spec asks for, or follow the job `handle` names to its
 * end; keep it, save it, and say what was made.
 */
export async function runMusicJob(
	spec: MusicTaskSpec,
	env: MusicJobEnv,
	handle?: MusicJobHandle
): Promise<MusicTaskResult> {
	const opts = {
		...env,
		conversationId: spec.conversationId ?? undefined,
		codeSessionId: spec.codeSessionId ?? undefined
	};
	let made: MusicResult;
	let servedBy: string;
	const notes = [...spec.notes];
	if (handle) {
		const entry = musicEntryForHandle(handle);
		const backend = musicBackendForEntry(entry);
		if (!backend) throw new Error(`${handle.backend} can't pick a song up again.`);
		servedBy = musicServedBy({ backend: handle.backend, url: handle.baseUrl });
		made = await backend.resume(handle, spec.request, opts);
	} else {
		const routed = await routeMusic(needOf(spec.request), {
			named: spec.model,
			signal: env.signal
		});
		servedBy = musicServedBy(routed.entry);
		const fitted = fitLength(spec.request, routed);
		if (fitted) notes.push(fitted);
		made = await routed.backend.generate(spec.request, opts);
	}
	const checked = await measuredSong(made, spec.request.durationSec);
	made = checked.made;
	return {
		hash: made.hash,
		mime: made.mime,
		title: spec.request.title,
		durationSec: made.durationSec,
		seed: made.seed,
		model: made.model,
		...(servedBy ? { servedBy } : {}),
		...(made.bpm ? { bpm: made.bpm } : {}),
		...(made.key ? { key: made.key } : {}),
		notes: [...notes, ...checked.notes],
		saved: spec.save ? await saveCachedAudio(spec.save, made.hash) : null
	};
}

/** The URL a finished task's song plays from. */
/** A song named by hash, put in the audio cache first when it is still bytes. */
export async function hashedSong(input: MusicInput, ctx: ToolContext): Promise<MusicInput> {
	if ('hash' in input) return input;
	const ext = input.name.toLowerCase().match(/\.([a-z0-9]+)$/)?.[1] ?? 'mp3';
	const mime = ext === 'mp3' || ext === 'wav' ? mimeFor(ext) : `audio/${ext}`;
	const stored = await invoke<StoredAudio>('audio_store_bytes', new Uint8Array(input.bytes), {
		headers: {
			'x-mime': mime,
			...(ctx.conversationId ? { 'x-conversation-id': ctx.conversationId } : {}),
			...(ctx.codeSessionId ? { 'x-code-session-id': ctx.codeSessionId } : {})
		}
	});
	return { name: input.name, hash: stored.hash };
}

/** Record the song as a task for the runner, and answer for the turn. */
export async function startMusicTask(
	request: MusicRequest,
	notes: string[],
	save: SaveTarget | null,
	ctx: ToolContext,
	model?: string
): Promise<ToolExecOutput> {
	const spec: MusicTaskSpec = {
		request: {
			...request,
			...(request.source ? { source: await hashedSong(request.source, ctx) } : {}),
			...(request.reference ? { reference: await hashedSong(request.reference, ctx) } : {})
		},
		notes,
		save: save && detachedTarget(save, ctx),
		...(model ? { model } : {}),
		conversationId: ctx.conversationId ?? null,
		codeSessionId: ctx.codeSessionId ?? null
	};
	const task = await invoke<BackgroundTask>('task_create', {
		kind: 'music',
		owner: taskOwner(ctx),
		label: `Making ${request.title}`,
		spec
	});
	upsertTask(task);
	return {
		...toolResult(
			`Started in the background (task ${task.id}). You'll get a notification turn here when it ` +
				'finishes, with the player line to place — do NOT poll for it; continue with other work or wrap up.'
		),
		artifacts: [{ kind: 'task' as const, taskId: task.id, label: task.label }]
	};
}

/** The description line for the `background` parameter. */
export const BACKGROUND_PARAM = {
	type: 'boolean',
	description:
		'Run it in the background: for several songs or a long one. The answer says it started, and ' +
		'the song arrives later as a notification. Default false.'
} as const;
