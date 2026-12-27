/**
 * Shared voice capture state: push-to-talk and constant listening, and who
 * has the microphone, a spoken conversation included (`conversation/`).
 *
 * Both the on-screen MicButton (hold the button to record, or right-click
 * for constant listening) and the global F2 push-to-talk hotkey go through
 * this module so the Rust side's microphone never gets double-started.
 * State is reactive so any subscriber (button, status indicator) re-renders
 * when capture starts / stops.
 */

import { rpc } from '#lib/ipc/rpc.ts';
import { listen } from '@tauri-apps/api/event';
import { getSettings } from '#lib/stores/settings.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import type { Heard } from '#lib/ipc/gen/Heard.ts';
import type { ListenEvent } from '#lib/ipc/gen/ListenEvent.ts';
import type { SpeechToTextReadyArgs } from '#lib/ipc/gen/SpeechToTextReadyArgs.ts';
import { listenDownloadProgress } from '#lib/models/progress.ts';
import { errMessage } from '#lib/utils/error.ts';
import { appendPhrase, parseDictation, removeAppended } from '#lib/audio/dictation.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import {
	cancelBrowserRecording,
	startBrowserRecording,
	stopBrowserRecording
} from '#lib/audio/browserMic.ts';

/** A browser page records with its own microphone, push-to-talk only. */
export function constantListeningAvailable(): boolean {
	return isTauriRuntime();
}

export type VoiceCaptureStatus =
	| 'idle'
	| 'recording'
	| 'processing'
	| 'downloading'
	| 'listening'
	| 'paused'
	/** A spoken conversation has the microphone; its own state is in `conversation/`. */
	| 'conversation';

let status = $state<VoiceCaptureStatus>('idle');
/** A speech model is on its way, for what was said or will be. */
let downloading = $state(false);
/** Phrases heard but not yet transcribed, while constant listening. */
let pendingPhrases = $state(0);

/** The composer constant listening dictates into. */
export interface DictationTarget {
	getText(): string;
	setText(text: string): void;
	/** Send the composer; false when it can't right now. */
	send(): Promise<boolean>;
}

// The constant listening session this window started, if any.
let session: number | null = null;
let owner: symbol | null = null;
let target: DictationTarget | null = null;
/** Exactly what the last phrase added, for "delete that". */
let lastSuffix: string | null = null;
let listening: Promise<unknown> | null = null;
let queue: Promise<void> = Promise.resolve();

/**
 * Every capture/transcription failure surfaces as an error toast — the old
 * inline MicButton error span clipped messages at 200px, truncating exactly
 * the errors the user needed to read.
 */
function toastError(message: string): void {
	showToast(message, { kind: 'error' });
}

export function getVoiceCaptureStatus(): VoiceCaptureStatus {
	return downloading && status === 'processing' ? 'downloading' : status;
}

export function isVoiceCaptureActive(): boolean {
	return status === 'recording';
}

export function getPendingPhrases(): number {
	return pendingPhrases;
}

/** Whether the MicButton holding `token` started the current constant listening. */
export function isListeningOwner(token: symbol): boolean {
	return session !== null && owner === token;
}

function resetListening(): void {
	session = null;
	owner = null;
	target = null;
	lastSuffix = null;
	pendingPhrases = 0;
	status = 'idle';
}

/**
 * Start constant listening into `dictationTarget`, owned by the MicButton
 * holding `ownerToken`. Gets the speech model ready (downloading it the first
 * time) before opening the mic.
 */
export async function startListening(
	ownerToken: symbol,
	dictationTarget: DictationTarget
): Promise<void> {
	if (status !== 'idle') return;
	if (!constantListeningAvailable()) {
		showToast('Constant listening needs the desktop app: hold the mic button to talk.');
		return;
	}
	status = 'processing';
	// One event at a time, so a slow send can't race the next phrase.
	listening ??= listen<ListenEvent>('voice://listen', (e) => {
		queue = queue
			.then(() => onListenEvent(e.payload))
			.catch((err: unknown) => {
				console.warn('Constant listening event failed:', err);
			});
	}).catch((e) => {
		listening = null;
		throw e;
	});
	try {
		await listening;
	} catch (e) {
		toastError(`Mic error: ${errMessage(e)}`);
		resetListening();
		return;
	}
	if (!(await ensureSpeechReady())) {
		status = 'idle';
		return;
	}
	try {
		const deviceName = getSettings().audioInputDevice || undefined;
		session = await rpc.voice_listen_start({ deviceName, ...speechSettings() });
		owner = ownerToken;
		target = dictationTarget;
		lastSuffix = null;
		pendingPhrases = 0;
		status = 'listening';
		if (playingMedia.size > 0) sendHold(true);
	} catch (e) {
		toastError(`Mic error: ${errMessage(e)}`);
		resetListening();
	}
}

/** Stop constant listening. Does nothing when this window isn't listening. */
export async function stopListening(): Promise<void> {
	if (session === null) return;
	resetListening();
	try {
		await rpc.voice_listen_stop();
	} catch (e) {
		console.warn('Stopping constant listening failed:', e);
	}
}

/** Told when sound in the page starts or stops, while a conversation is on. */
let holdConversation: ((hold: boolean) => void) | null = null;

/**
 * Take the microphone for a spoken conversation, so nothing else here opens
 * it. False when something has it. `onHold` is told when sound in the page
 * starts or stops.
 */
export function claimForConversation(onHold: (hold: boolean) => void): boolean {
	if (status !== 'idle') return false;
	status = 'conversation';
	holdConversation = onHold;
	return true;
}

/** The conversation is over. */
export function releaseConversation(): void {
	if (status !== 'conversation') return;
	status = 'idle';
	holdConversation = null;
}

/** Which tab's composer Shift+F2 dictates into. */
export type DictationSurface = 'chat' | 'shell' | 'code' | 'notebook';

interface RegisteredTarget {
	surface: DictationSurface;
	/** The conversation or session the composer is for, read when Shift+F2 picks one. */
	key: () => string | undefined;
	target: DictationTarget;
	/** Take what push-to-talk heard, as when the composer's own button did. */
	say: (text: string) => void;
}

// Every mounted composer, by its MicButton's token. Code and Shell keep a
// pane mounted per session, so several can share a surface.
// Not reactive on purpose: only F2 and Shift+F2 read it.
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const targets = new Map<symbol, RegisteredTarget>();

/** Offer a mounted composer to Shift+F2; the returned function takes it back. */
export function registerDictationTarget(token: symbol, entry: RegisteredTarget): () => void {
	targets.set(token, entry);
	return () => {
		targets.delete(token);
	};
}

/** The composer for `surface`, and for session `key` when the tab has several. */
function findTarget(
	surface: DictationSurface,
	key?: string
): [symbol, RegisteredTarget] | undefined {
	return [...targets].findLast(
		([, t]) => t.surface === surface && (key === undefined || t.key() === key)
	);
}

/** F2: give what was heard to a mounted composer. False when there is none. */
export function sayInto(surface: DictationSurface, key: string | undefined, text: string): boolean {
	const found = findTarget(surface, key);
	found?.[1].say(text);
	return found !== undefined;
}

/**
 * Shift+F2: stop listening, or start it into the composer for `surface`,
 * and for session `key` when the tab has several (Code, Shell). Nothing
 * during a conversation, which hears everything already.
 */
export async function toggleListeningFor(surface: DictationSurface, key?: string): Promise<void> {
	if (status === 'conversation') return;
	if (status === 'listening' || status === 'paused') {
		await stopListening();
		return;
	}
	const found = findTarget(surface, key);
	if (!found) {
		showToast('No composer to dictate into here');
		return;
	}
	await startListening(found[0], found[1].target);
}

// Audio or video playing in the page (generated speech, songs, previews):
// constant listening and a conversation hold while any of it is audible, as
// they do for read-aloud.
// Not reactive on purpose: only the hold logic reads it.
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const playingMedia = new Set<HTMLMediaElement>();

/** Whether the page plays sound now. */
export function isPagePlaying(): boolean {
	return playingMedia.size > 0;
}

function sendHold(hold: boolean): void {
	holdConversation?.(hold);
	if (session === null) return;
	void rpc.voice_listen_hold({ hold }).catch((e: unknown) => {
		console.warn('Holding constant listening failed:', e);
	});
}

function onMediaEvent(e: Event): void {
	const el = e.target;
	if (!(el instanceof HTMLMediaElement)) return;
	const wasPlaying = playingMedia.size > 0;
	if (!el.paused && !el.ended && !el.muted && el.volume > 0) playingMedia.add(el);
	else playingMedia.delete(el);
	const isPlaying = playingMedia.size > 0;
	if (isPlaying !== wasPlaying) sendHold(isPlaying);
}

const MEDIA_EVENTS = ['play', 'playing', 'pause', 'ended', 'emptied', 'volumechange'];

/** Hold constant listening, or a conversation, while the page plays sound; returns the remover. */
export function installMediaHold(doc: Document): () => void {
	// Media events don't bubble, so listen in the capture phase.
	for (const name of MEDIA_EVENTS) doc.addEventListener(name, onMediaEvent, true);
	return () => {
		for (const name of MEDIA_EVENTS) doc.removeEventListener(name, onMediaEvent, true);
		playingMedia.clear();
	};
}

async function onPhrase(text: string): Promise<void> {
	const t = target;
	if (!t) return;
	const d = parseDictation(text);
	if (d.kind === 'none') return;
	if (d.kind === 'delete') {
		const back = lastSuffix ? removeAppended(t.getText(), lastSuffix) : null;
		if (back === null) {
			showToast('Nothing to delete');
			return;
		}
		t.setText(back);
		lastSuffix = null;
		return;
	}
	if (d.text) {
		const next = appendPhrase(t.getText(), d.text);
		t.setText(next.text);
		lastSuffix = next.suffix;
	}
	if (d.kind === 'send') {
		if (await t.send()) lastSuffix = null;
		else showToast('Couldn’t send yet — say “send it” again');
	}
}

async function onListenEvent(e: ListenEvent): Promise<void> {
	if (session === null || e.session !== session) return;
	switch (e.type) {
		case 'Paused':
			status = e.paused ? 'paused' : 'listening';
			break;
		case 'PhraseQueued':
			pendingPhrases++;
			break;
		case 'Phrase':
			pendingPhrases = Math.max(0, pendingPhrases - 1);
			await onPhrase(e.text);
			break;
		case 'Error':
			toastError(`Transcription failed: ${e.message}`);
			break;
		case 'Notice':
			tellNotice(e.message);
			break;
		case 'NoSound':
			tellNoSound();
			break;
		case 'Stopped':
			resetListening();
			if (e.reason === 'Idle') showToast('Constant listening stopped after 5 minutes of silence');
			else if (e.reason === 'Device')
				toastError('Microphone disconnected — constant listening stopped');
			break;
	}
}

export async function startVoiceCapture(): Promise<void> {
	if (status !== 'idle') return;
	if (!isTauriRuntime()) {
		// Set first: the button's release may come while the browser asks.
		status = 'recording';
		try {
			await startBrowserRecording();
			// Let go while the browser was asking: nothing to keep.
			if (status !== 'recording') await cancelBrowserRecording();
		} catch (e) {
			status = 'idle';
			toastError(`Mic error: ${micMessage(e)}`);
		}
		return;
	}
	try {
		const deviceName = getSettings().audioInputDevice || undefined;
		await rpc.start_recording({ deviceName });
		status = 'recording';
		// It starts while they speak, and is up when they let go.
		ready = ensureSpeechReady();
	} catch (e) {
		toastError(`Mic error: ${errMessage(e)}`);
	}
}

/**
 * Abort the in-flight recording without transcribing — the audio is
 * discarded. Used when the user backs out of a push-to-talk gesture
 * (Esc, focus loss, or the pointer leaving the mic button).
 */
export async function cancelVoiceCapture(): Promise<void> {
	if (status !== 'recording') return;
	if (!isTauriRuntime()) {
		await cancelBrowserRecording();
		status = 'idle';
		return;
	}
	try {
		await rpc.stop_recording();
	} catch {
		// Best-effort abort — the recording singleton resets either way.
	}
	status = 'idle';
}

/**
 * Stop the in-flight recording and return the transcribed text. Resolves
 * to null on no-speech-detected, a muted microphone, a speech model that
 * can't be had, or any other error path — the reason surfaces as an error
 * toast.
 */
export async function stopAndTranscribe(): Promise<string | null> {
	if (status !== 'recording') return null;
	status = 'processing';
	try {
		const heard = await (isTauriRuntime() ? hearRecording() : hearBrowserRecording());
		if (!heard) return null;
		if (heard === 'silence') {
			tellNoSound();
			return null;
		}
		tellNotice(heard.notice);
		const text = heard.text.trim();
		if (!text) toastError('No speech detected');
		return text || null;
	} catch (e) {
		toastError(`Transcription failed: ${errMessage(e)}`);
		return null;
	} finally {
		status = 'idle';
	}
}

/** What this computer's microphone recorded; null without a speech model. */
async function hearRecording(): Promise<Heard | 'silence' | null> {
	const { wav: audio, silent } = await rpc.stop_recording();
	if (silent) return 'silence';
	if (!(await ready)) return null;
	return rpc.speech_to_text_transcribe({ audio, ...speechSettings() });
}

/** What the browser recorded, transcribed where Haruspex runs. */
function hearBrowserRecording(): Promise<Heard | 'silence'> {
	return showingDownload(() => stopBrowserRecording(speechSettings()));
}

/** The browser's refusal, in words: "Permission denied" says little. */
export function micMessage(e: unknown): string {
	if (e instanceof DOMException && e.name === 'NotAllowedError') {
		return "the browser wasn't allowed to use the microphone. Allow it in the site's settings.";
	}
	if (e instanceof DOMException && e.name === 'NotFoundError') return 'no microphone found.';
	return errMessage(e);
}

/** What Settings → Audio says to hear voice input with. */
export function speechSettings(): SpeechToTextReadyArgs {
	const { speechModel, speechLanguage } = getSettings();
	return { model: speechModel, language: speechLanguage };
}

/** The last notice shown, so a stand-in is announced once, not at each phrase. */
let lastNotice: string | null = null;

/** Say that whisper hears in Nano's place; null when Nano is back. */
export function tellNotice(notice: string | null): void {
	if (notice && notice !== lastNotice) showToast(notice);
	lastNotice = notice;
}

/** Say that the microphone gives only zeros, which even a quiet room doesn't. */
export function tellNoSound(): void {
	toastError('The microphone sends no sound. Is it muted?');
}

/** Run `work`, showing on the mic button when it downloads a speech model. */
async function showingDownload<T>(work: () => Promise<T>): Promise<T> {
	const stop = await listenDownloadProgress((p) => {
		if (/speech/i.test(p.stage)) downloading = true;
	}).catch(() => () => {});
	try {
		return await work();
	} finally {
		stop();
		downloading = false;
	}
}

/** Whether the speech model is up for the recording under way. */
let ready: Promise<boolean> = Promise.resolve(false);
/** The start under way, for a second gesture that comes before it is done. */
let starting: Promise<void> | null = null;

/**
 * Get the speech model Settings → Audio picks running, downloading it the
 * first time. Rejects with the reason in words when it can't be had.
 */
export function startSpeechModel(): Promise<void> {
	starting ??= showingDownload(() => rpc.speech_to_text_ready(speechSettings()))
		.then(tellNotice, (e: unknown) => {
			throw new Error(`Speech recognition isn’t ready: ${errMessage(e)}`);
		})
		.finally(() => {
			starting = null;
		});
	return starting;
}

/** `startSpeechModel`; false when it can't be had, and a toast says why. */
export async function ensureSpeechReady(): Promise<boolean> {
	try {
		await startSpeechModel();
		return true;
	} catch (e) {
		toastError(errMessage(e));
		return false;
	}
}
