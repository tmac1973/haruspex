/**
 * This device's microphone and speakers for a spoken conversation in a
 * browser page. The browser takes the speech out of what the microphone hears.
 */
import workletUrl from '#lib/audio/conversation/voiceWorklet.js?url&no-inline';
import { isAndroid } from '#lib/utils/touch.ts';

/** What the audio thread (`voiceWorklet.js`) is told. */
export type ToWorklet =
	| { action: 'speech'; id: number; pcm: ArrayBuffer }
	| { action: 'end'; id: number | null }
	| { action: 'pause' | 'resume' | 'clear' | 'reset' };

/** What it says: 20 ms of the microphone, or what has become of the speech. */
export type FromWorklet =
	| ArrayBuffer
	| { type: 'played'; id: number; done: boolean }
	/** `quietMs` before the end of the last 20 ms, the speech went quiet. */
	| { type: 'silent'; quietMs: number };

/** How long sound takes to the speakers, for a browser that doesn't say. */
const USUAL_LATENCY_MS = 200;

export class BrowserSound {
	private context: AudioContext | null = null;
	private stream: MediaStream | null = null;
	private node: AudioWorkletNode | null = null;
	private closed = false;
	/** The browser doesn't take the speech out of what the microphone hears. */
	echoes = false;

	/**
	 * To be made inside a click: browsers keep a page silent otherwise. `onEnd`
	 * is told when the microphone is gone.
	 *
	 * On Android the speakers wait for the microphone. An open microphone puts
	 * the phone in a call, whose volume its keys then change, and Chromium plays
	 * at that volume only what begins after that. What began before keeps the
	 * media volume, which can't be turned up from there. A page there stays
	 * allowed to sound after its first tap.
	 */
	constructor(
		private readonly hears: (message: FromWorklet) => void,
		private readonly onEnd: () => void
	) {
		if (!isAndroid()) this.speakers();
	}

	private speakers(): AudioContext {
		if (this.context) return this.context;
		const context = new AudioContext();
		this.context = context;
		this.wake();
		// A phone call stops it, for one.
		context.onstatechange = () => this.wake();
		return context;
	}

	/** Ask for the microphone, and connect it. Once is enough. */
	async open(): Promise<void> {
		if (this.node) return;
		this.stream = await navigator.mediaDevices.getUserMedia({
			audio: {
				echoCancellation: true,
				noiseSuppression: true,
				autoGainControl: true,
				channelCount: 1
			}
		});
		if (this.closed) return this.release();
		const [track] = this.stream.getAudioTracks();
		track.addEventListener('ended', this.onEnd);
		// Newer browsers can name what they take out.
		const takesOut: unknown = track.getSettings().echoCancellation;
		this.echoes = takesOut !== true && takesOut !== 'all';
		const context = this.speakers();
		await context.audioWorklet.addModule(workletUrl);
		if (this.closed) return;
		this.node = new AudioWorkletNode(context, 'haruspex-voice', {
			outputChannelCount: [1],
			channelCount: 1,
			channelCountMode: 'explicit'
		});
		this.node.port.onmessage = (e: MessageEvent<FromWorklet>) => this.hears(e.data);
		context.createMediaStreamSource(this.stream).connect(this.node);
		this.node.connect(context.destination);
	}

	tell(message: ToWorklet): void {
		this.node?.port.postMessage(message, message.action === 'speech' ? [message.pcm] : []);
	}

	/** How long what is played now takes to be heard. */
	get latencyMs(): number {
		return (this.context?.outputLatency ?? 0) * 1000 || USUAL_LATENCY_MS;
	}

	/** Go on, if the browser has stopped it. */
	wake(): void {
		if (this.closed || !this.context || this.context.state === 'running') return;
		void this.context.resume().catch(() => {});
	}

	close(): void {
		if (this.closed) return;
		this.closed = true;
		this.release();
		void this.context?.close().catch(() => {});
	}

	private release(): void {
		for (const track of this.stream?.getTracks() ?? []) track.stop();
	}
}
