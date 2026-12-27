/**
 * Push-to-talk in a browser (Remote control, haruspex-server): the page
 * records with this device's own microphone, and the computer Haruspex runs
 * on turns the clip into text (`voice_transcribe_upload`). The window
 * records with that computer's microphone instead (`voiceCapture.svelte.ts`).
 */

import type { Heard } from '#lib/ipc/gen/Heard.ts';
import type { SpeechToTextReadyArgs } from '#lib/ipc/gen/SpeechToTextReadyArgs.ts';
import { callRpc } from '#lib/ipc/transport.ts';
import { stageFile } from '#lib/ipc/upload.ts';

/** Shorter than this is a tap, not speech: nothing is sent. */
export const MIN_CLIP_MS = 300;
/** A shorter one without a sound, in seconds, may be over before the microphone has begun. */
const MIN_SILENT_S = 0.5;
/** Below this (-120 dB) there is no sound, as in Rust's `voice/silence.rs`. */
const NO_SOUND = 1e-6;

interface Recording {
	recorder: MediaRecorder;
	stream: MediaStream;
	chunks: Blob[];
	started: number;
	stopped: Promise<void>;
}

let current: Recording | null = null;

/** Why this page can't record, or null when it can. */
export function browserMicUnavailable(): string | null {
	if (typeof window === 'undefined') return 'No microphone here.';
	if (!window.isSecureContext) return 'The microphone needs this page over HTTPS.';
	if (!navigator.mediaDevices?.getUserMedia || typeof MediaRecorder === 'undefined') {
		return "This browser can't record.";
	}
	return null;
}

/** Start recording; the browser asks for the microphone the first time. */
export async function startBrowserRecording(): Promise<void> {
	if (current) return;
	const why = browserMicUnavailable();
	if (why) throw new Error(why);
	const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
	const recorder = new MediaRecorder(stream);
	const chunks: Blob[] = [];
	recorder.addEventListener('dataavailable', (e) => {
		if (e.data.size > 0) chunks.push(e.data);
	});
	const stopped = new Promise<void>((resolve) =>
		recorder.addEventListener('stop', () => resolve(), { once: true })
	);
	recorder.start();
	current = { recorder, stream, chunks, started: Date.now(), stopped };
}

/** Stop recording; the clip, or null when it was too short to hold speech. */
async function finish(): Promise<Blob | null> {
	const rec = current;
	if (!rec) return null;
	current = null;
	if (rec.recorder.state !== 'inactive') rec.recorder.stop();
	await rec.stopped;
	for (const track of rec.stream.getTracks()) track.stop();
	if (Date.now() - rec.started < MIN_CLIP_MS) return null;
	const blob = new Blob(rec.chunks, { type: rec.recorder.mimeType || 'audio/webm' });
	return blob.size > 0 ? blob : null;
}

/** Drop the recording unheard. */
export async function cancelBrowserRecording(): Promise<void> {
	await finish();
}

/** File name for a clip of `mime`, so ffmpeg on the other end knows it. */
export function clipName(mime: string): string {
	if (mime.includes('mp4')) return 'dictation.mp4';
	if (mime.includes('ogg')) return 'dictation.ogg';
	return 'dictation.webm';
}

/**
 * Whether there is no sound at all in a clip, as from a muted microphone. Only
 * the page can tell: the 16 bits that the clip is heard with have no room for
 * a very quiet one. False when the browser can't read its own clip.
 */
async function isSilent(clip: Blob): Promise<boolean> {
	try {
		const reader = new OfflineAudioContext(1, 1, 48_000);
		const sound = await reader.decodeAudioData(await clip.arrayBuffer());
		if (sound.duration < MIN_SILENT_S) return false;
		return sound.getChannelData(0).every((sample) => Math.abs(sample) < NO_SOUND);
	} catch (e) {
		console.warn('The recording could not be looked at:', e);
		return false;
	}
}

/**
 * Stop recording and return what was said: "" for a tap or when nobody spoke,
 * and 'silence' when the microphone sent no sound at all. `speech` is Settings →
 * Audio's speech model and spoken language.
 */
export async function stopBrowserRecording(
	speech: SpeechToTextReadyArgs
): Promise<Heard | 'silence'> {
	const clip = await finish();
	if (!clip) return { text: '', notice: null };
	const upload = await stageFile(new File([clip], clipName(clip.type), { type: clip.type }));
	const heard = await callRpc<Heard>('voice_transcribe_upload', { upload, ...speech });
	return !heard.text.trim() && (await isSilent(clip)) ? 'silence' : heard;
}
