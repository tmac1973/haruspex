/**
 * `generate_music`: a song from a description, made by the first music model
 * in Settings → Music generation that can make it (`#lib/music/route.ts`), or
 * the one the call names, kept in the audio cache and played in the answer.
 *
 * Chat and the Code tab only. The song is linked to the chat or Code session
 * that made it, so the cache keeps it as long as that does; the model is told
 * the player line to place, the step card plays it either way, and Chat puts
 * the line back if the answer leaves it out (`placeGeneratedAudio`).
 *
 * With a folder to write in (the Code tab's project, or Chat's working
 * folder) `path` also writes the file there, checked before the minutes of
 * work start, so a bad path fails at once (`_saveGenerated.ts`, which in
 * Chat asks the user before replacing a file). `save_generated` saves a song
 * made earlier.
 */
import { parseSeed, randomSeed } from '#lib/utils/random.ts';
import { errMessage } from '#lib/utils/error.ts';
import { getSettings } from '#lib/stores/settings.ts';
import { registerTool } from '#lib/agent/tools/registry.ts';
import {
	toolError,
	toolResult,
	type ToolContext,
	type ToolExecOutput
} from '#lib/agent/tools/types.ts';
import type { ToolDefinition } from '#lib/api.ts';
import {
	isSaveTarget,
	prepareSave,
	writeCached,
	type SaveTarget
} from '#lib/agent/tools/_saveGenerated.ts';
import { MusicBackendError, type MusicRequest } from '#lib/music/index.ts';
import type { MusicProgress, MusicResult } from '#lib/music/types.ts';
import { describeMusicProgress } from '#lib/music/progress.ts';
import { musicEntries, musicServedBy } from '#lib/music/entries.ts';
import { fitLength, needOf, refusalFor, routeMusic } from '#lib/music/route.ts';
import { musicCapabilityLine } from '#lib/music/capabilityLine.ts';
import { resolveScore, resolveSong } from '#lib/agent/tools/_musicSource.ts';
import { canRunInBackground } from '#lib/agent/tools/_imageJob.ts';
import {
	BACKGROUND_PARAM,
	measuredSong,
	musicAnswerText,
	savedLineOf,
	startMusicTask
} from '#lib/agent/tools/_musicJob.ts';
import { trimmed } from '#lib/utils/coerce.ts';
import { titleFromText } from '#lib/utils/format.ts';

export const MIN_SECONDS = 5;
/** The longest any model makes; each model's own limit is applied once it is chosen. */
export const MAX_SECONDS = 600;

/** What a request asked for, cleaned, with what was changed on the way. */
export interface MusicArgs {
	req: Omit<MusicRequest, 'seed'>;
	/** The seed asked for; a random one when none was. */
	seed?: number;
	path: string;
	overwrite: boolean;
	/** Asked to run in the background. */
	background: boolean;
	/** The music model the call named; the first that can, when none. */
	model?: string;
	notes: string[];
}

/** The format a path's extension asks for, `null` for none, `'bad'` for another. */
function formatOfPath(path: string): 'mp3' | 'wav' | null | 'bad' {
	const ext = path.toLowerCase().match(/\.([a-z0-9]+)$/)?.[1];
	if (!ext) return null;
	return ext === 'mp3' || ext === 'wav' ? ext : 'bad';
}

/** The length asked for, or the default, clamped to 5–600 with a note if it moved. */
function lengthOf(raw: unknown, defaultSec: number, notes: string[]): number {
	const asked = typeof raw === 'number' && Number.isFinite(raw) ? Math.round(raw) : defaultSec;
	const clamped = Math.min(MAX_SECONDS, Math.max(MIN_SECONDS, asked));
	if (clamped !== asked) notes.push(`Length set to ${clamped} s (5–${MAX_SECONDS}).`);
	return clamped;
}

/** The format: the path's extension wins, with a note. Null for a path that is neither. */
function formatOf(raw: unknown, path: string, notes: string[]): 'mp3' | 'wav' | null {
	const asked = raw === 'wav' ? 'wav' : 'mp3';
	const fromPath = path ? formatOfPath(path) : null;
	if (fromPath === 'bad') return null;
	if (fromPath && fromPath !== asked) {
		notes.push(`Saved as ${fromPath}, as the path says.`);
		return fromPath;
	}
	return asked;
}

/**
 * The `seed` parameter, shared with `edit_music`: the summary gives the seed
 * each song used, so a follow-up can change one thing and keep the rest.
 */
export const SEED_PARAM = {
	type: 'integer',
	description:
		'Reuse the seed of an earlier song to change one thing and keep the rest. Omit for a new one.'
};

/** The beats in a bar ACE takes ("2", "3", "4" or "6"), from "3" or "3/4". */
const METERS = ['2', '3', '4', '6'];
function meterOf(raw: unknown): string | undefined | null {
	if (raw === undefined || raw === null || raw === '') return undefined;
	const beats = String(raw).trim().split('/')[0];
	return METERS.includes(beats) ? beats : null;
}

/** Parse and clamp the arguments, or say what is wrong. */
export function parseMusicArgs(
	args: Record<string, unknown>,
	defaultSec: number
): MusicArgs | string {
	const caption = trimmed(args.caption);
	if (!caption) return 'generate_music needs a "caption".';
	const notes: string[] = [];
	const lyrics = trimmed(args.lyrics);
	const instrumental = args.instrumental === true || !lyrics;
	const durationSec = lengthOf(args.duration_seconds, defaultSec, notes);
	const path = trimmed(args.path);
	const format = formatOf(args.format, path, notes);
	if (!format) return 'path must end in .mp3 or .wav.';
	const bpm = typeof args.bpm === 'number' ? Math.round(args.bpm) : undefined;
	const seed = parseSeed(args.seed);
	if (typeof seed === 'string') return seed;
	const timeSignature = meterOf(args.time_signature);
	if (timeSignature === null) return 'time_signature must be 2/4, 3/4, 4/4 or 6/8.';
	return {
		req: {
			title: trimmed(args.title) || titleFromText(caption),
			caption,
			lyrics: instrumental ? undefined : lyrics,
			instrumental,
			durationSec,
			bpm: bpm && bpm >= 40 && bpm <= 220 ? bpm : undefined,
			key: trimmed(args.key) || undefined,
			language: trimmed(args.language) || undefined,
			timeSignature,
			format
		},
		seed,
		path,
		overwrite: args.overwrite === true,
		background: args.background === true,
		...(trimmed(args.model) ? { model: trimmed(args.model) } : {}),
		notes
	};
}

/** Make the song `args` asks for and answer with its player line; `edit_music` shares it. */
export async function runMusic(args: MusicArgs, ctx: ToolContext): Promise<ToolExecOutput> {
	let target: SaveTarget | null = null;
	if (args.path) {
		const settled = await prepareSave(args.path, args.overwrite, ctx, 'generate_music');
		if (!isSaveTarget(settled)) return settled;
		target = settled;
	}
	const seed = args.seed ?? randomSeed();
	if (canRunInBackground({ background: args.background }, ctx)) {
		return startMusicTask({ ...args.req, seed }, args.notes, target, ctx, args.model);
	}

	const started = Date.now();
	let latest: MusicProgress | null = null;
	const show = () =>
		ctx.onProgress?.(describeMusicProgress(latest, Math.round((Date.now() - started) / 1000)));
	const tick = setInterval(show, 1000);
	let made: MusicResult;
	let servedBy: string;
	const req = { ...args.req, seed };
	const notes = [...args.notes];
	try {
		show();
		const routed = await routeMusic(needOf(args.req), {
			named: args.model,
			signal: ctx.signal
		});
		servedBy = musicServedBy(routed.entry);
		const fitted = fitLength(req, routed);
		if (fitted) notes.push(fitted);
		made = await routed.backend.generate(req, {
			signal: ctx.signal,
			conversationId: ctx.conversationId,
			codeSessionId: ctx.codeSessionId,
			onProgress: (p) => {
				latest = p;
				show();
			}
		});
	} catch (e) {
		if (e instanceof MusicBackendError && e.kind === 'cancelled') throw e;
		return toolResult(toolError(`Could not make it: ${errMessage(e)}`));
	} finally {
		clearInterval(tick);
	}

	const checked = await measuredSong(made, req.durationSec);
	made = checked.made;
	const title = args.req.title;
	let saved: string | null = null;
	if (target) {
		const failed = await writeCached(target, { kind: 'audio', hash: made.hash }, ctx);
		saved = savedLineOf(target, failed);
	}
	return {
		result: musicAnswerText({
			made: { ...made, servedBy },
			title,
			saved,
			notes: [...notes, ...checked.notes]
		}),
		artifacts: [{ kind: 'audio', mime: made.mime, src: made.url, title }]
	};
}

/**
 * Make `parsed` a cover of the score `args.score` names, or say why it can't
 * be: asked before the score is read, so the refusal says what to change.
 * A song's score brings its length, unless the call gave one.
 */
async function withScore(
	parsed: MusicArgs,
	args: Record<string, unknown>,
	ctx: ToolContext
): Promise<string | null> {
	if (trimmed(args.style_reference)) return 'Give score or style_reference, not both.';
	const refused = trimmed(args.model)
		? null
		: await refusalFor({ task: 'cover', uploads: false, score: true }, ctx.signal);
	if (refused) return `${refused} Leave out score.`;
	const score = await resolveScore(trimmed(args.score), ctx);
	if (typeof score === 'string') return score;
	parsed.req.task = 'cover';
	parsed.req.score = score.text;
	if (score.seconds && typeof args.duration_seconds !== 'number') {
		parsed.req.durationSec = Math.min(
			MAX_SECONDS,
			Math.max(MIN_SECONDS, Math.round(score.seconds))
		);
	}
	return null;
}

/** The `model` parameter, offered with two or more music models. */
export const MODEL_PARAM = {
	type: 'string',
	description: 'The music model to use, by name. Leave out to use the first model that can do this.'
};

const builtSchemas = new Map<string, { key: string; schema: ToolDefinition }>();

/**
 * The schema as the music models in Settings stand: `model` as an enum of
 * their names, each with what it can do, or no `model` for one. A model no
 * probe has answered yet is named without the rest. `edit_music` shares it.
 */
export function musicToolSchema(schema: ToolDefinition): ToolDefinition {
	const entries = musicEntries();
	const key = JSON.stringify(entries.map((e) => [e.name, e.caps]));
	const name = schema.function.name;
	const have = builtSchemas.get(name);
	if (have?.key === key) return have.schema;
	const params = schema.function.parameters as { properties: Record<string, unknown> };
	const properties = { ...params.properties };
	if (entries.length < 2) {
		delete properties.model;
	} else {
		const lines = entries.map((e) =>
			e.caps ? `${e.name}: ${musicCapabilityLine(e.caps).text}.` : e.name
		);
		properties.model = {
			...MODEL_PARAM,
			description: `${MODEL_PARAM.description} In the order tried: ${lines.join(' ')}`,
			enum: entries.map((e) => e.name)
		};
	}
	const built = {
		...schema,
		function: { ...schema.function, parameters: { ...params, properties } }
	};
	builtSchemas.set(name, { key, schema: built });
	return built;
}

registerTool({
	category: 'music',
	schema: {
		type: 'function',
		function: {
			name: 'generate_music',
			description:
				'Make a song or instrumental from a description, with the music models in ' +
				'Settings → Music generation. Takes a minute or more. Use it when the user asks for music, a song ' +
				'or a soundtrack.',
			parameters: {
				type: 'object',
				properties: {
					caption: {
						type: 'string',
						description: 'Genre, mood, instruments and tempo feel, as comma-separated tags.'
					},
					lyrics: {
						type: 'string',
						description:
							'Song lyrics with [verse]/[chorus] section tags. Every line is sung, so no stage directions. Omit for an instrumental.'
					},
					instrumental: {
						type: 'boolean',
						description: 'No vocals. Default: true without lyrics.'
					},
					duration_seconds: {
						type: 'number',
						description:
							'Length, 5 to 600; a model that makes shorter songs makes its longest. Default from Settings → Music generation.'
					},
					bpm: { type: 'integer', description: 'Tempo, 40 to 220. Omit to let it choose.' },
					key: { type: 'string', description: 'Key, e.g. "C major". Omit to let it choose.' },
					language: { type: 'string', description: 'ISO code of the lyrics, e.g. "en".' },
					time_signature: {
						type: 'string',
						enum: ['2/4', '3/4', '4/4', '6/8'],
						description: 'Omit to let it choose.'
					},
					seed: SEED_PARAM,
					format: { type: 'string', enum: ['mp3', 'wav'], description: 'Default mp3.' },
					title: { type: 'string', description: 'A short title for the player and the file.' },
					path: {
						type: 'string',
						description: 'Also save it here, in the working folder, ending .mp3 or .wav.'
					},
					overwrite: { type: 'boolean', description: 'Replace an existing file. Default false.' },
					style_reference: {
						type: 'string',
						description:
							'A song whose sound (voice, timbre) to borrow: "attached" for audio the user ' +
							'attached, a haruspex-audio:// URL from this conversation, or an audio file in the ' +
							'working folder. For just a voice, pass ' +
							'vocals that edit_music extract_instrument pulled out.'
					},
					score: {
						type: 'string',
						description:
							'A cover that keeps a tune and chords; the caption sets the style. An .abc file in ' +
							'the working folder, or the haruspex-audio:// URL of a song an ACE Music model made. ' +
							'Give its lyrics again to keep the words.'
					},
					model: MODEL_PARAM,
					background: BACKGROUND_PARAM
				},
				required: ['caption']
			}
		}
	},
	liveSchema: (schema) => musicToolSchema(schema),
	displayLabel: (args) => `music: ${String(args.title ?? args.caption ?? '').slice(0, 60)}`,
	execute: async (args, ctx) => {
		const parsed = parseMusicArgs(args, getSettings().musicDefaultDurationSec);
		if (typeof parsed === 'string') return toolResult(toolError(parsed));
		if (trimmed(args.score)) {
			const failed = await withScore(parsed, args, ctx);
			if (failed) return toolResult(toolError(failed));
		}
		if (trimmed(args.style_reference)) {
			// Before reading the song, so the refusal says what to change, as
			// services' `make_song` does. A model the call names says so itself.
			const refused = trimmed(args.model)
				? null
				: await refusalFor({ task: 'text2music', uploads: true }, ctx.signal);
			if (refused) return toolResult(toolError(`${refused} Leave out style_reference.`));
			const ref = await resolveSong(trimmed(args.style_reference), 'style_reference', ctx);
			if (typeof ref === 'string') return toolResult(toolError(ref));
			parsed.req.reference = ref.input;
		}
		return runMusic(parsed, ctx);
	}
});
