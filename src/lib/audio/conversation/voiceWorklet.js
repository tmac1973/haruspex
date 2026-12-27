/**
 * The microphone and the speakers of a spoken conversation in a browser page,
 * on the browser's audio thread. The browser loads this file as it stands, so
 * it is plain JavaScript and imports nothing. `browserSound.ts` is its other end
 * and has the types of what goes between them.
 *
 * One processor does both, so that what it says of the speakers comes in order
 * with what the microphone heard.
 */

/**
 * @typedef {import('./browserSound.ts').ToWorklet} ToWorklet
 * @typedef {import('./browserSound.ts').FromWorklet} FromWorklet
 */

// The audio thread's own globals, which TypeScript doesn't know.
const { AudioWorkletProcessor, registerProcessor, sampleRate } = /** @type {any} */ (globalThis);

/** The rates of the conversation's socket. */
const MIC_RATE = 16_000;
const SPEECH_RATE = 24_000;
/** A message from the microphone holds 20 ms. */
const FRAME = MIC_RATE / 50;
/** Below this (-120 dB) there is no sound, as in Rust's `voice/silence.rs`. */
const NO_SOUND = 1e-6;
/** Speech that breaks off, or goes on after that, fades for 5 ms, so it doesn't click. */
const FADE = Math.round(sampleRate / 200);
/** So much of a sentence has to be here before it sounds: the network has hiccups. */
const AHEAD = Math.round(sampleRate / 8);
/** Speech below this (-50 dB) is too quiet to come back as an echo. */
const AUDIBLE = 0.003;

/** The weights that one output sample of the resampler is made with, for input at up to 48 kHz. */
const TAPS = 32;
/** Where the resampler cuts off, as a share of the lower of the two rates. */
const CUTOFF = 0.45;

/** @param {number} a @param {number} b @returns {number} */
const commonDivisor = (a, b) => (b === 0 ? a : commonDivisor(b, a % b));
/** @param {number} x */
const sinc = (x) => (x === 0 ? 1 : Math.sin(Math.PI * x) / (Math.PI * x));

/** Changes the rate of a stream with a windowed sinc, as Rust's `voice/sinc.rs` does. */
export class Resampler {
	/** @param {number} from @param {number} to */
	constructor(from, to) {
		const divisor = commonDivisor(from, to);
		/** Outputs are `step / filters.length` input samples apart. */
		this.step = from / divisor;
		this.taps = TAPS * Math.ceil(from / 48_000);
		const half = this.taps / 2;
		const cutoff = (CUTOFF * Math.min(from, to)) / from;
		const phases = to / divisor;
		/** One for each position that an output can have between two inputs. */
		this.filters = Array.from({ length: phases }, (_, phase) => {
			const filter = Float32Array.from({ length: this.taps }, (_, tap) => {
				const x = tap - (half - 1) - phase / phases;
				return sinc(2 * cutoff * x) * (0.5 + 0.5 * Math.cos((Math.PI * x) / half));
			});
			const sum = filter.reduce((a, b) => a + b, 0);
			return filter.map((weight) => weight / sum);
		});
		/** Input that is still needed, after half a filter of silence. */
		this.input = new Float32Array(half - 1);
		this.at = 0;
		this.phase = 0;
	}

	/** @param {Float32Array} samples */
	push(samples) {
		const { filters, taps } = this;
		const input = new Float32Array(this.input.length + samples.length);
		input.set(this.input);
		input.set(samples, this.input.length);
		const output = [];
		while (this.at + taps <= input.length) {
			const filter = filters[this.phase];
			let sum = 0;
			for (let i = 0; i < taps; i++) sum += input[this.at + i] * filter[i];
			output.push(sum);
			this.phase += this.step;
			this.at += Math.floor(this.phase / filters.length);
			this.phase %= filters.length;
		}
		// The step may be longer than the filter.
		const done = Math.min(this.at, input.length);
		this.input = input.slice(done);
		this.at -= done;
		return Float32Array.from(output);
	}

	/** What half a filter still holds back at the end. */
	finish() {
		return this.push(new Float32Array(this.taps / 2));
	}
}

/** What the page hears, in frames of 20 ms. */
class Microphone {
	/** @param {(frame: ArrayBuffer) => void} send */
	constructor(send) {
		this.send = send;
		this.resampler = new Resampler(sampleRate, MIC_RATE);
		this.frame = new Int16Array(FRAME);
		this.filled = 0;
		/** There is a sound in this frame. */
		this.sounds = false;
	}

	/** How much it has heard that hasn't been sent. */
	get waitingMs() {
		return (this.filled / MIC_RATE) * 1000;
	}

	/** @param {Float32Array} samples */
	hears(samples) {
		for (const sample of this.resampler.push(samples)) {
			this.frame[this.filled++] = Math.max(-1, Math.min(1, sample)) * 32767;
			this.sounds ||= Math.abs(sample) >= NO_SOUND;
			if (this.filled < FRAME) continue;
			// 16 bits are too few for a very quiet room, and the host takes nothing
			// but zeros for a muted microphone.
			if (this.sounds && this.frame.every((s) => s === 0)) this.frame[0] = 1;
			this.send(this.frame.buffer);
			this.frame = new Int16Array(FRAME);
			this.filled = 0;
			this.sounds = false;
		}
	}
}

/** One sentence that the page was sent. */
class Sentence {
	/** @param {number} id */
	constructor(id) {
		this.id = id;
		this.resampler = new Resampler(SPEECH_RATE, sampleRate);
		/** @type {Float32Array[]} */
		this.parts = [];
		/** How much of the first part has sounded. */
		this.at = 0;
		this.left = 0;
		/** Nothing more comes of it. */
		this.whole = false;
		/** Enough of it was there to begin, and it hasn't run out since. */
		this.flows = false;
		/** The host knows that it sounds. */
		this.told = false;
	}

	/** @param {Float32Array} part */
	add(part) {
		if (part.length === 0) return;
		this.parts.push(part);
		this.left += part.length;
	}

	next() {
		const [part] = this.parts;
		const sample = part[this.at++];
		this.left--;
		if (this.at === part.length) {
			this.parts.shift();
			this.at = 0;
		}
		return sample;
	}

	/** What is next, without taking it. @param {number} most */
	ahead(most) {
		const samples = [];
		for (const [i, part] of this.parts.entries()) {
			if (samples.length >= most) break;
			const from = i === 0 ? this.at : 0;
			samples.push(...part.subarray(from, from + most - samples.length));
		}
		return samples;
	}
}

/** What the page says, sentence by sentence. */
class Speaker {
	/**
	 * @param {(id: number, done: boolean) => void} played
	 * @param {(quiet: number) => void} silent
	 */
	constructor(played, silent) {
		this.played = played;
		this.silent = silent;
		/** @type {Sentence[]} */
		this.sentences = [];
		this.paused = false;
		/** What still sounds of speech that broke off. */
		this.fading = new Float32Array(0);
		/** How far speech that goes on has faded in. */
		this.risen = FADE;
		/** Speech sounded in the last block. */
		this.sounds = false;
		/** The host takes speech for audible until it hears that it isn't. */
		this.owesSilence = false;
		/** For how many samples nothing has been audible. */
		this.quiet = 0;
	}

	/** @param {number} id @param {ArrayBuffer} pcm */
	speech(id, pcm) {
		let last = this.sentences.at(-1);
		if (last?.id !== id) this.sentences.push((last = new Sentence(id)));
		last.add(last.resampler.push(Float32Array.from(new Int16Array(pcm), (s) => s / 32768)));
		if (!this.paused) this.owesSilence = true;
	}

	/** @param {number | null} id */
	end(id) {
		const sentence = this.sentences.find((s) => s.id === id);
		if (!sentence || sentence.whole) return;
		sentence.add(sentence.resampler.finish());
		sentence.whole = true;
	}

	pause() {
		this.breakOff();
		this.paused = true;
		const [sentence] = this.sentences;
		if (sentence) sentence.told = false;
	}

	resume() {
		this.paused = false;
		if (this.sentences.length > 0) this.owesSilence = true;
	}

	clear() {
		this.breakOff();
		this.sentences = [];
	}

	/** The host has nothing any more, and neither has this. */
	reset() {
		this.clear();
		this.paused = false;
		this.owesSilence = false;
	}

	/** Fade out what sounds. It keeps its place, to go on from there. */
	breakOff() {
		const [sentence] = this.sentences;
		if (!this.sounds || !sentence) return;
		this.fading = Float32Array.from(sentence.ahead(FADE), (s, i) => s * (1 - i / FADE));
		this.sounds = false;
		this.risen = 0;
	}

	/** The sentence that can sound now. */
	ready() {
		for (;;) {
			const [sentence] = this.sentences;
			if (this.paused || !sentence) return null;
			sentence.flows ||= sentence.whole || sentence.left >= AHEAD;
			if (sentence.left > 0) return sentence.flows ? sentence : null;
			sentence.flows = false;
			if (!sentence.whole) return null;
			this.sentences.shift();
			this.played(sentence.id, true);
		}
	}

	/** @param {Float32Array} out */
	fill(out) {
		let at = Math.min(this.fading.length, out.length);
		out.set(this.fading.subarray(0, at));
		this.fading = this.fading.subarray(at);
		let sentence = null;
		while (at < out.length && (sentence = this.ready())) {
			if (!sentence.told) this.played(sentence.id, false);
			sentence.told = true;
			while (at < out.length && sentence.left > 0) {
				const loud = this.risen < FADE ? this.risen++ / FADE : 1;
				out[at++] = sentence.next() * loud;
			}
		}
		// The last sentence is over when its last sample was played.
		if (sentence?.left === 0) this.ready();
		this.sounds = at === out.length && sentence !== null;
		out.fill(0, at);
		const audible = out.findLastIndex((sample) => Math.abs(sample) > AUDIBLE);
		this.quiet = audible < 0 ? this.quiet + out.length : out.length - 1 - audible;
		const over = this.paused || this.sentences.length === 0;
		if (!this.owesSilence || !over || this.fading.length > 0) return;
		this.owesSilence = false;
		this.silent(this.quiet);
	}
}

class VoiceProcessor extends AudioWorkletProcessor {
	constructor() {
		super();
		/** @param {FromWorklet} message @param {ArrayBuffer[]} [moved] */
		const tell = (message, moved) => this.port.postMessage(message, moved);
		this.microphone = new Microphone((frame) => tell(frame, [frame]));
		this.speaker = new Speaker(
			(id, done) => tell({ type: 'played', id, done }),
			(quiet) => {
				const quietMs = (quiet / sampleRate) * 1000 - this.microphone.waitingMs;
				tell({ type: 'silent', quietMs });
			}
		);
		/** @param {MessageEvent<ToWorklet>} event */
		this.port.onmessage = ({ data }) => {
			if (data.action === 'speech') this.speaker.speech(data.id, data.pcm);
			else if (data.action === 'end') this.speaker.end(data.id);
			else this.speaker[data.action]();
		};
	}

	/** @param {Float32Array[][]} inputs @param {Float32Array[][]} outputs */
	process([[heard]], [[out]]) {
		// Without a microphone's sound, silence keeps the host's time.
		this.microphone.hears(heard ?? new Float32Array(out.length));
		this.speaker.fill(out);
		return true;
	}
}

registerProcessor('haruspex-voice', VoiceProcessor);
