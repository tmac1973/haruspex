import { describe, expect, it } from 'vitest';
import type { CoreToolStepUpdate } from '#lib/stores/chat/coreDriver.ts';
import { applyCoreToolStep } from '#lib/stores/chat/coreDriver.ts';
import { CoreTurnStream } from '#lib/stores/chat/coreStream.ts';
import { roundLead, roundPlacer, type RoundHost } from './coreRounds';

function step(id: string, status = 'running'): CoreToolStepUpdate {
	return { stepId: id, toolName: 'fs_edit_text', status, label: id, detail: null };
}

/** A session view, and a turn fed to it the way the Code driver feeds it. */
function turn() {
	const host: RoundHost = { searchSteps: [], live: { streamingContent: '' } };
	const placer = roundPlacer(host);
	const stream = new CoreTurnStream();
	return {
		host,
		round() {
			stream.newRound();
			placer.onRound(stream.round);
		},
		text(t: string) {
			stream.text(t);
			placer.onRound(stream.round);
		},
		reasoning(t: string) {
			stream.reasoning(t);
			placer.onRound(stream.round);
		},
		step(s: CoreToolStepUpdate) {
			host.searchSteps = placer.place(applyCoreToolStep(host.searchSteps, s), s);
		}
	};
}

describe('roundLead', () => {
	it('keeps the text without reasoning or calls written as text', () => {
		const lead = roundLead({
			display: '',
			text: '<think>hmm</think>Now the renderer:<tool_call>{"name":"x","arguments":{}}</tool_call>',
			reasoning: 'from the channel'
		});
		expect(lead).toEqual({ lead: 'Now the renderer:', reasoning: 'from the channel\n\nhmm' });
	});

	it('gives nothing for a round that wrote nothing', () => {
		expect(roundLead({ display: '', text: '  ', reasoning: '' })).toEqual({});
	});
});

describe('roundPlacer', () => {
	it("puts each round's text on the first step it led to", () => {
		const t = turn();
		t.round();
		t.text('First, the recipe data:');
		expect(t.host.live.streamingContent).toBe('First, the recipe data:');
		t.step(step('a'));
		t.step(step('b'));
		expect(t.host.live.streamingContent).toBe('');
		t.step(step('a', 'done'));
		t.round();
		t.text('Now the renderer:');
		t.step(step('c'));
		t.round();
		t.text('Build passes.');

		expect(t.host.searchSteps.map((s) => [s.id, s.lead])).toEqual([
			['a', 'First, the recipe data:'],
			['b', undefined],
			['c', 'Now the renderer:']
		]);
		// The answer streams on its own, not after every earlier round.
		expect(t.host.live.streamingContent).toBe('Build passes.');
	});

	it("puts each round's reasoning on its step, not under the steps", () => {
		const t = turn();
		t.round();
		t.reasoning('plan one');
		t.step(step('a'));
		t.round();
		t.reasoning('plan two');
		expect(t.host.live.streamingContent).toBe('<think>plan two');
		t.step(step('b'));
		expect(t.host.searchSteps.map((s) => s.reasoning)).toEqual(['plan one', 'plan two']);
	});

	it('leaves a step that already has its text alone when it ends', () => {
		const t = turn();
		t.round();
		t.text('Editing:');
		t.step(step('a'));
		t.step(step('a', 'done'));
		expect(t.host.searchSteps).toHaveLength(1);
		expect(t.host.searchSteps[0]).toMatchObject({ lead: 'Editing:', status: 'done' });
	});
});
