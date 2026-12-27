/** The audio thread's part of a conversation in a browser, block by block. */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { FromWorklet, ToWorklet } from '#lib/audio/conversation/browserSound.ts';

const RATE = 48_000;
/** What the browser gives a processor at a time. */
const BLOCK = 128;

interface Processor {
	port: { onmessage: (e: { data: ToWorklet }) => void };
	process(inputs: Float32Array[][], outputs: Float32Array[][]): boolean;
}

const h = vi.hoisted(() => {
	const h = { said: [] as unknown[], make: null as unknown as new () => unknown };
	Object.assign(globalThis, {
		sampleRate: 48_000,
		AudioWorkletProcessor: class {
			port = { postMessage: (message: unknown) => h.said.push(message) };
		},
		registerProcessor: (_: string, processor: new () => unknown) => (h.make = processor)
	});
	return h;
});

import { Resampler } from '#lib/audio/conversation/voiceWorklet.js';

const tone = (hz: number, seconds: number, rate = RATE, loud = 0.5) =>
	Float32Array.from({ length: rate * seconds }, (_, i) => {
		return loud * Math.sin((2 * Math.PI * hz * i) / rate);
	});
const loudest = (samples: ArrayLike<number>) =>
	Array.from(samples).reduce((most, s) => Math.max(most, Math.abs(s)), 0);

let page: Processor;
/** What the microphone hears next. */
let room: Float32Array | null;
/** What has come out of the speakers. */
let heard: number[];

const tell = (data: ToWorklet) => page.port.onmessage({ data });
const said = () => h.said.filter((m) => !(m instanceof ArrayBuffer)) as FromWorklet[];
const frames = () =>
	h.said.filter((m) => m instanceof ArrayBuffer).map((m) => new Int16Array(m as ArrayBuffer));

/** Send `seconds` of a sentence, in the host's parts of 100 ms. */
function speech(id: number, seconds: number, sound = tone(300, seconds, 24_000)) {
	const pcm = Int16Array.from(sound, (s) => s * 32767);
	for (let at = 0; at < pcm.length; at += 2400) {
		tell({ action: 'speech', id, pcm: pcm.slice(at, at + 2400).buffer });
	}
}
function sentence(id: number, seconds: number, sound?: Float32Array<ArrayBuffer>) {
	speech(id, seconds, sound);
	tell({ action: 'end', id });
}

/** Let `seconds` go by; what comes out of the speakers. */
function runs(seconds: number): number[] {
	const from = heard.length;
	while (heard.length - from < seconds * RATE) {
		const out = new Float32Array(BLOCK);
		const input = room ? [room.slice(heard.length, heard.length + BLOCK)] : [];
		expect(page.process([input], [[out]])).toBe(true);
		heard.push(...out);
	}
	return heard.slice(from);
}
/** How many samples of `samples` sound. */
const sounding = (samples: number[]) => samples.filter((s) => s !== 0).length / RATE;

beforeEach(() => {
	h.said = [];
	heard = [];
	room = null;
	page = new h.make() as Processor;
});

describe('the microphone', () => {
	it('goes out in frames of 20 ms at 16 kHz', () => {
		room = tone(1000, 1);
		runs(1);
		expect(frames().every((f) => f.length === 320)).toBe(true);
		expect(frames()).toHaveLength(49);
		expect(loudest(frames()[20]) / 32767).toBeCloseTo(0.5, 1);
	});

	it('goes on as silence when there is no sound at all, since it tells the time', () => {
		runs(0.5);
		expect(frames().length).toBeGreaterThanOrEqual(24);
		expect(loudest(frames()[3])).toBe(0);
	});

	it('never makes a very quiet room silent, as only a muted microphone is', () => {
		// Too quiet for 16 bits.
		room = tone(300, 0.5, RATE, 1e-5);
		runs(0.5);
		expect(frames().slice(1).map(loudest)).toEqual(Array(23).fill(1));
		// What the browser's filters leave of a sound that is over.
		h.said = [];
		room = tone(300, 1, RATE, 1e-9);
		runs(0.5);
		expect(frames().slice(1).map(loudest)).toEqual(Array(24).fill(0));
	});
});

describe('the change of rate', () => {
	it.each([8000, 16_000, 24_000, 44_100, 48_000, 96_000])('is right from %i Hz', (rate) => {
		const resampler = new Resampler(rate, 16_000);
		const out: number[] = [];
		const input = tone(1000, 0.5, rate);
		for (let at = 0; at < input.length; at += BLOCK) {
			out.push(...resampler.push(input.slice(at, at + BLOCK)));
		}
		out.push(...resampler.finish());
		expect(Math.abs(out.length - 8000)).toBeLessThanOrEqual(8);
		const right = tone(1000, 0.5, 16_000);
		const off = out.slice(100, 7900).map((s, i) => s - right[i + 100]);
		expect(loudest(off)).toBeLessThan(0.01);
	});

	it('keeps out what 16 kHz can’t hold, which would come back as another sound', () => {
		const out = new Resampler(RATE, 16_000).push(tone(11_000, 0.2));
		expect(loudest(out.slice(100))).toBeLessThan(0.02);
	});
});

describe('speech', () => {
	it('plays the sentences one after the other, and says what sounds and when it is quiet', () => {
		sentence(1, 0.3);
		sentence(2, 0.2);
		const out = runs(1);
		expect(sounding(out)).toBeCloseTo(0.5, 1);
		expect(loudest(out)).toBeCloseTo(0.5, 1);
		expect(said()).toEqual([
			{ type: 'played', id: 1, done: false },
			{ type: 'played', id: 1, done: true },
			{ type: 'played', id: 2, done: false },
			{ type: 'played', id: 2, done: true },
			{ type: 'silent', quietMs: expect.any(Number) }
		]);
	});

	it('counts the silence at the end of a sentence, and what the microphone still holds', () => {
		const sound = new Float32Array(24_000 * 0.5);
		sound.set(tone(300, 0.2, 24_000));
		sentence(1, 0.5, sound);
		// Until it says so, block by block.
		while (said().length < 3) runs(BLOCK / RATE);
		const sent = frames().length * 20;
		const { quietMs } = said()[2] as { quietMs: number };
		// It was last heard at 200 ms, and the last frame ended at `sent`.
		expect(sent - quietMs).toBeGreaterThan(198);
		expect(sent - quietMs).toBeLessThan(203);
	});

	it('waits for a little more than one part, so a slow network doesn’t break it up', () => {
		speech(1, 0.1);
		expect(sounding(runs(0.2))).toBe(0);
		expect(said()).toEqual([]);
		speech(1, 0.1);
		expect(sounding(runs(0.1))).toBeCloseTo(0.1, 2);
	});

	it('begins a short sentence at once when it is whole', () => {
		sentence(1, 0.05);
		expect(sounding(runs(0.1))).toBeCloseTo(0.05, 2);
		expect(said().at(-1)).toMatchObject({ type: 'silent' });
	});

	it('is neither done nor quiet when more of it is late', () => {
		speech(1, 0.2);
		runs(0.5);
		expect(said()).toEqual([{ type: 'played', id: 1, done: false }]);
		speech(1, 0.2);
		tell({ action: 'end', id: 1 });
		expect(sounding(runs(0.5))).toBeCloseTo(0.2, 2);
		expect(said().slice(1)).toEqual([
			{ type: 'played', id: 1, done: true },
			{ type: 'silent', quietMs: expect.any(Number) }
		]);
	});

	it('goes on from where a pause stopped it, and says that it sounds again', () => {
		sentence(1, 1);
		runs(0.3);
		tell({ action: 'pause' });
		const paused = runs(0.3);
		// It fades, and doesn't break off with a click.
		expect(sounding(paused)).toBeGreaterThan(0.003);
		expect(sounding(paused)).toBeLessThan(0.006);
		expect(said().slice(1)).toEqual([{ type: 'silent', quietMs: expect.any(Number) }]);
		tell({ action: 'resume' });
		expect(sounding(runs(1))).toBeCloseTo(0.7, 1);
		expect(said().slice(2)).toEqual([
			{ type: 'played', id: 1, done: false },
			{ type: 'played', id: 1, done: true },
			{ type: 'silent', quietMs: expect.any(Number) }
		]);
	});

	it('says so again too after a pause that came as it waited for more', () => {
		speech(1, 0.2);
		runs(0.3);
		tell({ action: 'pause' });
		runs(0.1);
		speech(1, 0.2);
		tell({ action: 'resume' });
		runs(0.1);
		expect(said()).toEqual([
			{ type: 'played', id: 1, done: false },
			{ type: 'silent', quietMs: expect.any(Number) },
			{ type: 'played', id: 1, done: false }
		]);
	});

	it('says that it is quiet when it is cleared before it sounded', () => {
		speech(1, 0.1);
		tell({ action: 'clear' });
		runs(0.01);
		expect(said()).toEqual([{ type: 'silent', quietMs: expect.any(Number) }]);
		// Nothing was sent since, so there is nothing to say.
		tell({ action: 'pause' });
		tell({ action: 'clear' });
		runs(0.1);
		expect(said()).toHaveLength(1);
	});

	it('drops everything on a clear, and plays what comes after it', () => {
		sentence(1, 1);
		sentence(2, 1);
		runs(0.2);
		tell({ action: 'clear' });
		sentence(3, 0.2);
		expect(sounding(runs(1))).toBeCloseTo(0.2, 1);
		expect(said().filter((m) => 'id' in m && m.id === 2)).toEqual([]);
		expect(said().slice(-3)).toEqual([
			{ type: 'played', id: 3, done: false },
			{ type: 'played', id: 3, done: true },
			{ type: 'silent', quietMs: expect.any(Number) }
		]);
	});

	it('stays paused through a clear', () => {
		sentence(1, 1);
		runs(0.2);
		tell({ action: 'pause' });
		runs(0.1);
		tell({ action: 'clear' });
		sentence(2, 0.2);
		expect(sounding(runs(0.3))).toBe(0);
		tell({ action: 'resume' });
		expect(sounding(runs(0.3))).toBeCloseTo(0.2, 1);
	});

	it('forgets everything on a reset, a pause too, and says nothing of it', () => {
		sentence(1, 1);
		runs(0.2);
		tell({ action: 'pause' });
		runs(0.1);
		const before = said().length;
		tell({ action: 'reset' });
		runs(0.1);
		expect(said()).toHaveLength(before);
		sentence(1, 0.2);
		expect(sounding(runs(0.3))).toBeCloseTo(0.2, 1);
	});
});
