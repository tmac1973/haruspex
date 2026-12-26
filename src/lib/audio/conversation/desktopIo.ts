/** A spoken conversation on this computer's microphone and speakers (Rust's `voice_conversation`). */
import { listen } from '@tauri-apps/api/event';
import type { ConversationIo } from '#lib/audio/conversation/io.ts';
import { KOKORO } from '#lib/audio/pocketVoices.ts';
import { speechSettings, startSpeechModel, tellNotice } from '#lib/audio/voiceCapture.svelte.ts';
import type { ConversationEvent } from '#lib/ipc/gen/ConversationEvent.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { listenDownloadProgress } from '#lib/models/progress.ts';
import { DEFAULT_TTS_VOICE, getSettings } from '#lib/stores/settings.ts';
import { errMessage } from '#lib/utils/error.ts';

const EVENT = 'voice://conversation';
/** The downloads a start can make; another one may run at the same time. */
const OURS = /speech|turn detector|conversation voice/i;

/** The last conversation's end, which the next one waits for: they share the microphone. */
let ending: Promise<void> = Promise.resolve();

export function desktopIo(): ConversationIo {
	let session: number | null = null;
	let stopped = false;
	let unlisten: (() => void) | null = null;
	/** Rust's start, once it has been asked for. */
	let starting: Promise<number> | null = null;
	let onEvent: (event: ConversationEvent) => void = () => {};
	/** Events that came before the start gave the session's id. */
	const early: ConversationEvent[] = [];
	let orders: Promise<void> = Promise.resolve();

	const heard = (event: ConversationEvent) => {
		if (stopped) return;
		if (session === null) early.push(event);
		// A plain `listen` hears other windows' events too.
		else if (event.session === session) onEvent(event);
	};

	const checkGoing = () => {
		if (stopped) throw new Error('The conversation was turned off before it started.');
	};

	/** One order at a time: Rust may take two that are under way in any order. */
	const order = (run: () => Promise<void>, failed?: (reason: string) => void) => {
		orders = orders
			.then(() => (stopped || session === null ? undefined : run()))
			.catch((e: unknown) => {
				console.warn('voice conversation: an order failed:', errMessage(e));
				failed?.(errMessage(e));
			});
	};

	const prepare = async () => {
		await startSpeechModel();
		checkGoing();
		const turnModel = await turnModelPath();
		checkGoing();
		return { turnModel, voice: await readyVoice(checkGoing) };
	};

	const start = async (onDownloading: (downloading: boolean) => void) => {
		const stopListening = await listen<ConversationEvent>(EVENT, (e) => heard(e.payload));
		if (stopped) stopListening();
		else unlisten = stopListening;
		checkGoing();
		const { turnModel, voice } = await showingDownload(prepare, onDownloading);
		await ending;
		checkGoing();
		const { audioInputDevice, audioOutputDevice, ttsVoice } = getSettings();
		const { model, language } = speechSettings();
		starting = rpc.voice_conversation_start({
			deviceName: audioInputDevice || null,
			outputDevice: audioOutputDevice || null,
			voice,
			ttsVoice: ttsVoice || DEFAULT_TTS_VOICE,
			speechModel: model,
			speechLanguage: language,
			turnModelPath: turnModel
		});
		session = await starting;
		checkGoing();
		for (const event of early.splice(0)) heard(event);
	};

	return {
		start(events, onDownloading) {
			onEvent = events;
			return start(onDownloading);
		},
		say(id, text) {
			order(
				() => rpc.voice_conversation_say({ id, text }),
				(message) => {
					if (session !== null) heard({ type: 'Error', session, message, id });
				}
			);
		},
		hush: () => order(() => rpc.voice_conversation_hush()),
		resume: () => order(() => rpc.voice_conversation_resume()),
		hold: (on) => order(() => rpc.voice_conversation_hold({ hold: on })),
		stop() {
			if (stopped) return;
			stopped = true;
			unlisten?.();
			if (starting) ending = end(starting);
		}
	};
}

/** Turn off Rust's conversation, also one that gets going just after it was asked to stop. */
async function end(starting: Promise<number>): Promise<void> {
	const stop = () =>
		rpc.voice_conversation_stop().catch((e: unknown) => {
			console.warn('voice conversation: could not be stopped:', errMessage(e));
		});
	await stop();
	const started = await starting.then(
		() => true,
		() => false
	);
	if (started) await stop();
}

/**
 * The setting for the voice, or Kokoro when that one can't be had.
 * `checkGoing` throws once nobody waits for it any more.
 */
async function readyVoice(checkGoing: () => void): Promise<string> {
	const { conversationVoice: voice } = getSettings();
	const pocket = await rpc.pocket_tts_download({ voice }).catch((e: unknown) => {
		checkGoing();
		tellNotice(
			`Kokoro is speaking, because the conversation voice wasn't downloaded: ${errMessage(e)}`
		);
		return false;
	});
	checkGoing();
	if (pocket) return voice;
	await rpc.tts_initialize();
	checkGoing();
	return KOKORO;
}

/** The turn detector's file, downloaded the first time. */
async function turnModelPath(): Promise<string> {
	return (await rpc.voice_turn_model_path()) ?? (await rpc.voice_turn_model_download());
}

/** Run `work`, telling `on` when it downloads something and when it is done. */
async function showingDownload<T>(
	work: () => Promise<T>,
	on: (downloading: boolean) => void
): Promise<T> {
	const stop = await listenDownloadProgress((p) => {
		if (OURS.test(p.stage)) on(true);
	}).catch(() => () => {});
	try {
		return await work();
	} finally {
		stop();
		on(false);
	}
}
