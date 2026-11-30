import { describe, it, expect } from 'vitest';
import { fallbackFrames, newFrames, planClips, type GenerateItem } from './plan';
import { LTX_CONTINUE_MODEL, LTX_MODEL, foxSpec } from '#lib/testing/sequenceSpecs.ts';

const gen = (items: ReturnType<typeof planClips>['items']) =>
	items.filter((i): i is GenerateItem => i.kind === 'generate');

function snowOnly(reanchor: number) {
	const spec = foxSpec();
	spec.reanchor_every = reanchor;
	return gen(planClips(spec, LTX_CONTINUE_MODEL, true).items).filter(
		(i) => i.section === 'snow' && !i.join
	);
}

describe('planClips on a model that continues clips', () => {
	it('continues each clip from the one before and keeps all but the last', () => {
		const snow = snowOnly(0);
		expect(snow[0]).toMatchObject({ start: { kind: 'keyframe', section: 'snow' }, keep: true });
		expect(snow[0].continues).toBeUndefined();
		for (let i = 1; i < snow.length; i++) {
			expect(snow[i].continues).toEqual({ id: snow[i - 1].id, overlapFrames: 25 });
			// The last frame stays the fallback.
			expect(snow[i].start).toEqual({ kind: 'lastFrameOf', id: snow[i - 1].id });
		}
		expect(snow.slice(0, -1).every((i) => i.keep)).toBe(true);
		expect(snow[snow.length - 1].keep).toBeUndefined();
		// 60 s at 24 fps: 121 + n × 96 new frames, so more clips than by last frame.
		const shown = snow.reduce((n, i) => n + newFrames(i), 0);
		expect(shown).toBeGreaterThanOrEqual(1440);
		expect(shown).toBeLessThan(1440 + 8);
		expect(snow.length).toBe(15);
	});

	it('asks a fallback for as many new frames, in LTX frame counts', () => {
		for (const item of snowOnly(0).slice(1)) {
			const f = fallbackFrames(item);
			expect((f - 1) % 8).toBe(0);
			// By last frame it repeats one frame, which the cut drops.
			expect(f - 1).toBe(newFrames(item));
		}
	});

	it('joins a re-anchor clip by last frame on both sides', () => {
		const snow = snowOnly(6);
		const r = snow.findIndex((i) => i.end?.kind === 'reanchor');
		expect(r).toBe(5);
		expect(snow[r].continues).toBeUndefined();
		expect(snow[r].keep).toBeUndefined();
		expect(snow[r - 1].keep).toBeUndefined();
		expect(snow[r + 1].continues).toBeUndefined();
		expect(snow[r + 1].keep).toBe(true);
		expect(snow[r + 2].continues?.id).toBe(snow[r + 1].id);
	});

	it('plans as before on a model that cannot continue, or whose clips are too short', () => {
		const before = gen(planClips(foxSpec(), LTX_MODEL, true).items);
		expect(before.some((i) => i.continues || i.keep)).toBe(false);
		const short = {
			...LTX_CONTINUE_MODEL,
			limits: { ...LTX_CONTINUE_MODEL.limits, maxFrames: 25, defaultFrames: 25 }
		};
		const items = gen(planClips(foxSpec(), short, true).items);
		expect(items.some((i) => i.continues || i.keep)).toBe(false);
	});

	it('keeps transitions on last frames', () => {
		const join = gen(planClips(foxSpec(), LTX_CONTINUE_MODEL, true).items).find((i) => i.join);
		expect(join?.continues).toBeUndefined();
		expect(join?.start.kind).toBe('lastFrameOf');
	});
});
