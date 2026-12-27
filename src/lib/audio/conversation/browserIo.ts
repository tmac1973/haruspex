/**
 * A spoken conversation in a browser page (Remote control, haruspex-server):
 * this device's microphone and speakers, and the engine where Haruspex runs,
 * at the other end of the socket `/api/v1/voice` (core's `http_api/voice.rs`).
 */
import { BrowserSound, type FromWorklet } from '#lib/audio/conversation/browserSound.ts';
import type { ConversationIo, IoEvent } from '#lib/audio/conversation/io.ts';
import { showingDownload } from '#lib/audio/conversation/showingDownload.ts';
import { micMessage } from '#lib/audio/voiceCapture.svelte.ts';
import type { ConversationEvent } from '#lib/ipc/gen/ConversationEvent.ts';
import type { VoiceMessage } from '#lib/ipc/gen/VoiceMessage.ts';
import type { VoiceOrder } from '#lib/ipc/gen/VoiceOrder.ts';
import type { VoiceReady } from '#lib/ipc/gen/VoiceReady.ts';
import { isTouchScreen } from '#lib/utils/touch.ts';

/** How long to wait before each new try, after the connection was lost. */
const RETRY_AFTER_MS = [1000, 2000, 5000];
/** Haruspex says something every 20 s. After so long without, it can't be reached. */
const GONE_AFTER_MS = 45_000;
const READY_WITHIN_MS = 10_000;
/** The first of the codes that Haruspex closes a conversation with: it isn't to be tried again. */
const FIRST_CLOSE_CODE = 4000;

const LOST = 'The connection to Haruspex was lost.';
const NO_DEVICE = 'The microphone or speakers were disconnected.';
const IN_BACKGROUND = 'The conversation stopped: it needs this page open and the screen on.';

/** Whether this browser has what a conversation needs. */
export function browserCanTalk(): boolean {
	if (typeof window === 'undefined' || !window.isSecureContext) return false;
	return !!navigator.mediaDevices?.getUserMedia && typeof AudioWorkletNode !== 'undefined';
}

export function browserIo(): ConversationIo {
	return new BrowserIo();
}

class BrowserIo implements ConversationIo {
	private onEvent: (event: IoEvent) => void = () => {};
	/** How the start is settled, until it is. */
	private begins: { resolve: () => void; reject: (why: Error) => void } | null = null;
	private over = false;
	private sound: BrowserSound | null = null;
	private socket: WebSocket | null = null;
	/** The engine at the other end has started. */
	private live = false;
	private tries = 0;
	private nextTry: ReturnType<typeof setTimeout> | undefined;
	private silence: ReturnType<typeof setTimeout> | undefined;
	/** The speakers echo, so a new engine takes turns from its start. */
	private takeTurns = false;
	/** Why Haruspex is about to close the conversation. */
	private why: string | null = null;
	private screen: WakeLockSentinel | null = null;

	start(onEvent: (event: IoEvent) => void, onDownloading: (on: boolean) => void): Promise<void> {
		this.onEvent = onEvent;
		// Before anything is waited for: this is still the user's click.
		this.sound = new BrowserSound(
			(message) => this.sounds(message),
			() => this.end(NO_DEVICE)
		);
		document.addEventListener('visibilitychange', this.onVisibility);
		void this.keepScreenOn();
		const begun = () =>
			new Promise<void>((resolve, reject) => {
				this.begins = { resolve, reject };
				void this.connect();
			});
		return showingDownload(begun, onDownloading);
	}

	say = (id: number, text: string) => this.order({ type: 'say', id, text });
	hush = () => this.order({ type: 'hush' });
	resume = () => this.order({ type: 'resume' });
	hold = (on: boolean) => this.order({ type: 'hold', on });

	stop(): void {
		if (this.over) return;
		this.over = true;
		document.removeEventListener('visibilitychange', this.onVisibility);
		clearTimeout(this.nextTry);
		this.leave();
		this.sound?.close();
		void this.screen?.release().catch(() => {});
	}

	/** Stop it, and say why. */
	private end(why: string): void {
		if (this.over) return;
		this.stop();
		if (this.begins) this.begins.reject(new Error(why));
		else this.onEvent({ type: 'Ended', why });
	}

	// The way to Haruspex.

	private async connect(): Promise<void> {
		// Why a socket was refused can't be read, so ask first.
		const answer = await askReady().catch(() => null);
		if (this.over) return;
		if (!answer) return this.tryAgain();
		if (!answer.ready) return this.end(answer.reason ?? LOST);
		try {
			await this.sound?.open();
		} catch (e) {
			return this.end(`Mic error: ${micMessage(e)}`);
		}
		if (this.over) return;
		this.takeTurns ||= this.sound?.echoes ?? false;
		this.open();
	}

	private open(): void {
		const url = new URL('/api/v1/voice', location.href);
		url.protocol = url.protocol.replace('http', 'ws');
		const socket = new WebSocket(url);
		socket.binaryType = 'arraybuffer';
		this.socket = socket;
		this.why = null;
		this.isThere();
		socket.onopen = () => {
			const start: VoiceOrder = { type: 'start', takeTurns: this.takeTurns };
			socket.send(JSON.stringify(start));
		};
		// What one that was given up still says is about another engine.
		socket.onmessage = (e: MessageEvent<ArrayBuffer | string>) => {
			if (socket === this.socket) this.hears(e.data);
		};
		socket.onclose = ({ code }) => {
			if (socket !== this.socket) return;
			if (code >= FIRST_CLOSE_CODE) this.end(this.why ?? LOST);
			else this.lost(false);
		};
	}

	/** Haruspex has said something. */
	private isThere(): void {
		clearTimeout(this.silence);
		this.silence = setTimeout(() => this.lost(true), GONE_AFTER_MS);
	}

	private leave(): void {
		const { socket } = this;
		this.socket = null;
		this.live = false;
		clearTimeout(this.silence);
		socket?.close();
	}

	private lost(late: boolean): void {
		const { live } = this;
		this.leave();
		this.sound?.tell({ action: 'reset' });
		if (live) this.onEvent({ type: 'Lost', late });
		this.tryAgain();
	}

	private tryAgain(): void {
		const after = RETRY_AFTER_MS[this.tries++];
		if (after === undefined) return this.end(LOST);
		this.nextTry = setTimeout(() => void this.connect(), after);
	}

	/** Before the engine has started, orders would be for nobody. */
	private order(order: VoiceOrder): void {
		if (this.live) this.socket?.send(JSON.stringify(order));
	}

	private hears(data: ArrayBuffer | string): void {
		this.isThere();
		if (typeof data !== 'string') {
			const id = new DataView(data).getUint32(0, true);
			return this.sound?.tell({ action: 'speech', id, pcm: data.slice(4) });
		}
		const message = JSON.parse(data) as VoiceMessage | ConversationEvent;
		switch (message.type) {
			case 'alive':
				return;
			case 'output': {
				const { action, id } = message;
				return this.sound?.tell(action === 'end' ? { action, id } : { action });
			}
			case 'Error':
				// No conversation's own, so it is why the socket closes now.
				if (message.session !== 0) break;
				this.why = message.message;
				return;
			case 'TakingTurns':
				this.takeTurns = true;
				break;
			case 'Started':
				this.live = true;
				this.tries = 0;
				this.begins?.resolve();
				this.begins = null;
		}
		this.onEvent(message);
	}

	// This device.

	private sounds(message: FromWorklet): void {
		if (message instanceof ArrayBuffer) {
			if (this.live) this.socket?.send(message);
		} else if (message.type === 'played') {
			this.order(message);
		} else {
			const latencyMs = (this.sound?.latencyMs ?? 0) - message.quietMs;
			this.order({ type: 'silent', latencyMs });
		}
	}

	private onVisibility = () => {
		if (!document.hidden) {
			this.sound?.wake();
			void this.keepScreenOn();
		} else if (isTouchScreen()) {
			// A phone takes the microphone away from a page that isn't seen.
			this.end(IN_BACKGROUND);
		}
	};

	/** The browser lets go of it each time that the page is hidden. */
	private async keepScreenOn(): Promise<void> {
		if (document.hidden || !navigator.wakeLock) return;
		// A phone that saves its battery refuses.
		const screen = await navigator.wakeLock.request('screen').catch(() => null);
		if (this.over) void screen?.release().catch(() => {});
		else this.screen = screen;
	}
}

/** Whether Haruspex can hold a conversation with this page. Rejects when it can't be reached. */
async function askReady(): Promise<VoiceReady> {
	const res = await fetch('/api/v1/voice/ready', {
		credentials: 'same-origin',
		signal: AbortSignal.timeout(READY_WITHIN_MS)
	});
	const answer = (await res.json()) as VoiceReady;
	if (typeof answer.ready !== 'boolean') throw new Error(`no answer: ${res.status}`);
	return answer;
}
