/**
 * This device's microphone and speakers for a spoken conversation in a
 * browser page. The browser takes the speech out of what the microphone hears.
 */
import workletUrl from '#lib/audio/conversation/voiceWorklet.js?url&no-inline';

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
	private readonly context = new AudioContext();
	private stream: MediaStream | null = null;
	private node: AudioWorkletNode | null = null;
	private closed = false;
	/** The browser doesn't take the speech out of what the microphone hears. */
	echoes = false;

	/**
	 * To be made inside a click: browsers keep a page silent otherwise. `onEnd`
	 * is told when the microphone is gone.
	 */
	constructor(
		private readonly hears: (message: FromWorklet) => void,
		private readonly onEnd: () => void
	) {
		this.wake();
		// A phone call stops it, for one.
		this.context.onstatechange = () => this.wake();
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
		await this.context.audioWorklet.addModule(workletUrl);
		if (this.closed) return;
		this.node = new AudioWorkletNode(this.context, 'haruspex-voice', {
			outputChannelCount: [1],
			channelCount: 1,
			channelCountMode: 'explicit'
		});
		this.node.port.onmessage = (e: MessageEvent<FromWorklet>) => this.hears(e.data);
		this.context.createMediaStreamSource(this.stream).connect(this.node);
		this.node.connect(this.context.destination);
	}

	tell(message: ToWorklet): void {
		this.node?.port.postMessage(message, message.action === 'speech' ? [message.pcm] : []);
	}

	/** How long what is played now takes to be heard. */
	get latencyMs(): number {
		return this.context.outputLatency * 1000 || USUAL_LATENCY_MS;
	}

	/** Go on, if the browser has stopped it. */
	wake(): void {
		if (this.closed || this.context.state === 'running') return;
		void this.context.resume().catch(() => {});
	}

	close(): void {
		if (this.closed) return;
		this.closed = true;
		this.release();
		void this.context.close().catch(() => {});
	}

	private release(): void {
		for (const track of this.stream?.getTracks() ?? []) track.stop();
	}
}
