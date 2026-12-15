import { describe, expect, it } from 'vitest';
import type { SearchStep } from '#lib/agent/turnTypes.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import type { SubtaskCard } from '#lib/ipc/gen/SubtaskCard.ts';
import {
	activeBackgroundSubtasks,
	activeSubtasks,
	addSubtaskCost,
	applySessionSubtaskEvent,
	applySubtaskEvent,
	markSubtasksStopped
} from './coreSubtasks.ts';

const PARENT = 'code-7';
const CHILD = `${PARENT}#subtask-0123456789ab`;

const card: SubtaskCard = {
	id: 'call_1',
	session: CHILD,
	label: 'foo callers',
	task: 'Find every caller of foo.',
	mode: 'read',
	status: 'queued',
	report: null,
	error: null,
	startedAt: null,
	endedAt: null,
	background: false,
	ownModel: false
};

const delegateStep: SearchStep = {
	id: 'call_1',
	toolName: 'delegate',
	query: 'foo callers',
	status: 'running'
};

function update(c: Partial<SubtaskCard>, session = PARENT): CoreEvent {
	return {
		type: 'subtaskUpdate',
		session_id: session,
		turn_id: 't1',
		step_id: c.id ?? 'call_1',
		subtask: { ...card, ...c }
	};
}

function childStep(id: string, status: string, session = CHILD): CoreEvent {
	return {
		type: 'toolStep',
		session_id: session,
		turn_id: 't2',
		step_id: id,
		tool_name: 'code_grep',
		status,
		label: 'foo'
	};
}

function withCardOn(steps: SearchStep[]): SearchStep[] {
	return applySubtaskEvent(steps, PARENT, update({ status: 'running', startedAt: 5 }))!.steps;
}

describe('applySubtaskEvent', () => {
	it('puts core’s card on the delegate step it belongs to', () => {
		const effect = applySubtaskEvent([delegateStep], PARENT, update({}));
		expect(effect?.steps[0].subtask).toMatchObject({
			id: 'call_1',
			session: CHILD,
			label: 'foo callers',
			status: 'queued',
			steps: []
		});
		expect(effect?.usage).toBeUndefined();
	});

	it('moves the card on and keeps the steps it had', () => {
		let steps = withCardOn([delegateStep]);
		steps = applySubtaskEvent(steps, PARENT, childStep('c1', 'done'))!.steps;
		steps = applySubtaskEvent(
			steps,
			PARENT,
			update({ status: 'done', report: 'bar.ts:3', startedAt: 5, endedAt: 9 })
		)!.steps;
		expect(steps[0].subtask).toMatchObject({ status: 'done', report: 'bar.ts:3', endedAt: 9 });
		expect(steps[0].subtask?.steps.map((s) => s.id)).toEqual(['c1']);
	});

	it('ignores another session’s card and a card for a step it lacks', () => {
		expect(applySubtaskEvent([delegateStep], PARENT, update({}, 'code-8'))).toBeNull();
		expect(applySubtaskEvent([], PARENT, update({}))).toBeNull();
	});

	it('files the subtask’s own steps on its card, not in the turn', () => {
		let steps = withCardOn([delegateStep]);
		steps = applySubtaskEvent(steps, PARENT, childStep('c1', 'running'))!.steps;
		steps = applySubtaskEvent(steps, PARENT, childStep('c1', 'done'))!.steps;
		expect(steps).toHaveLength(1);
		expect(steps[0].subtask?.steps).toHaveLength(1);
		expect(steps[0].subtask?.steps[0]).toMatchObject({ id: 'c1', status: 'done' });
	});

	it('leaves the turn’s own steps and other sessions’ subtasks alone', () => {
		const steps = withCardOn([delegateStep]);
		expect(applySubtaskEvent(steps, PARENT, childStep('x', 'done', PARENT))).toBeNull();
		expect(applySubtaskEvent(steps, PARENT, childStep('x', 'done', 'code-8#subtask-1'))).toBeNull();
		// A subtask of this session whose card hasn't come yet.
		expect(
			applySubtaskEvent(steps, PARENT, childStep('x', 'done', `${PARENT}#subtask-ffffffffffff`))
		).toBeNull();
	});

	it('adds a subtask’s model calls to its card and hands them on for the totals', () => {
		let steps = withCardOn([delegateStep]);
		const usage: CoreEvent = {
			type: 'usageUpdate',
			session_id: CHILD,
			prompt_tokens: 900,
			completion_tokens: 100,
			total_tokens: 1000
		};
		const first = applySubtaskEvent(steps, PARENT, usage)!;
		expect(first.session).toBe(CHILD);
		expect(first.usage).toEqual({ prompt_tokens: 900, completion_tokens: 100, total_tokens: 1000 });
		steps = applySubtaskEvent(first.steps, PARENT, usage)!.steps;
		expect(steps[0].subtask?.tokens).toBe(2000);
		// The card's next head keeps them.
		steps = applySubtaskEvent(steps, PARENT, update({ status: 'done' }))!.steps;
		expect(steps[0].subtask?.tokens).toBe(2000);
	});

	it('hands on the cost a call reports, and whether the subtask runs on its own model', () => {
		const own = applySubtaskEvent(
			[delegateStep],
			PARENT,
			update({ status: 'running', ownModel: true })
		)!.steps;
		const usage: CoreEvent = {
			type: 'usageUpdate',
			session_id: CHILD,
			prompt_tokens: 900,
			completion_tokens: 100,
			total_tokens: 1000,
			cost: 0.02
		};
		const effect = applySubtaskEvent(own, PARENT, usage)!;
		expect(effect.usage).toEqual({
			prompt_tokens: 900,
			completion_tokens: 100,
			total_tokens: 1000,
			cost: 0.02
		});
		expect(effect.ownModel).toBe(true);
		expect(applySubtaskEvent(withCardOn([delegateStep]), PARENT, usage)!.ownModel).toBe(undefined);
		expect(
			applySessionSubtaskEvent({ searchSteps: own, messageSteps: {} }, PARENT, usage)
		).toMatchObject({
			ownModel: true,
			usage: { cost: 0.02 }
		});
	});

	it('keeps one picture per subtask, on its newest step that has one', () => {
		let steps = withCardOn([delegateStep]);
		const shot = (id: string): CoreEvent => ({
			...(childStep(id, 'done') as Extract<CoreEvent, { type: 'toolStep' }>),
			images: ['data:image/png;base64,' + id]
		});
		steps = applySubtaskEvent(steps, PARENT, shot('a'))!.steps;
		steps = applySubtaskEvent(steps, PARENT, shot('b'))!.steps;
		const pictures = steps[0].subtask?.steps.map((s) => s.artifacts?.length ?? 0);
		expect(pictures).toEqual([0, 1]);
	});

	it('adds a priced call’s cost to its subtask’s card only', () => {
		let steps = withCardOn([delegateStep, { ...delegateStep, id: 'other' }]);
		steps = addSubtaskCost(steps, CHILD, 0.25);
		steps = addSubtaskCost(steps, CHILD, 0.5);
		expect(steps[0].subtask?.costUsd).toBe(0.75);
		expect(steps[1].subtask).toBeUndefined();
		expect(addSubtaskCost(steps, 'code-7#subtask-ffffffffffff', 1)).toBe(steps);
	});
});

describe('applySessionSubtaskEvent', () => {
	it('follows a background subtask onto the saved message that holds its card', () => {
		const saved = withCardOn([delegateStep]);
		const view = { searchSteps: [], messageSteps: { 3: saved } };
		const effect = applySessionSubtaskEvent(view, PARENT, childStep('c1', 'done'));
		expect(effect?.searchSteps).toBeUndefined();
		expect(effect?.messageSteps?.[3][0].subtask?.steps.map((s) => s.id)).toEqual(['c1']);
	});

	it('prefers the running turn, and hands on a finished one’s notice', () => {
		const live = withCardOn([delegateStep]);
		const view = { searchSteps: live, messageSteps: {} };
		const effect = applySessionSubtaskEvent(
			view,
			PARENT,
			update({ status: 'done', background: true, notice: 'Subtask "foo callers" (done): r' })
		);
		expect(effect?.searchSteps?.[0].subtask?.status).toBe('done');
		expect(effect?.notice).toBe('Subtask "foo callers" (done): r');
		expect(applySessionSubtaskEvent(view, 'code-8', update({ notice: 'x' }))).toBeNull();
	});

	it('lists the background subtasks still running, for closing the session', () => {
		const running = applySubtaskEvent(
			[delegateStep],
			PARENT,
			update({ status: 'running', background: true })
		)!.steps;
		const done = applySubtaskEvent(
			[{ ...delegateStep, id: 'call_2' }],
			PARENT,
			update({ id: 'call_2', status: 'done', background: true })
		)!.steps;
		expect(
			activeBackgroundSubtasks({ searchSteps: withCardOn([delegateStep]), messageSteps: {} })
		).toEqual([]);
		expect(
			activeBackgroundSubtasks({ searchSteps: [], messageSteps: { 1: running, 2: done } })
		).toEqual(['call_1']);
	});

	it('marks the stopped background subtasks’ saved cards stopped, and no others', () => {
		const running = applySubtaskEvent(
			[delegateStep],
			PARENT,
			update({ status: 'running', background: true })
		)!.steps;
		const done = applySubtaskEvent(
			[{ ...delegateStep, id: 'call_2' }],
			PARENT,
			update({ id: 'call_2', status: 'done', background: true, endedAt: 5 })
		)!.steps;
		const view = { searchSteps: [], messageSteps: { 1: running, 2: done } };
		const marked = markSubtasksStopped(view, activeBackgroundSubtasks(view), 99);
		expect(marked.messageSteps[1][0].subtask).toMatchObject({ status: 'stopped', endedAt: 99 });
		expect(marked.messageSteps[2][0].subtask).toMatchObject({ status: 'done', endedAt: 5 });
		expect(activeBackgroundSubtasks(marked)).toEqual([]);
	});

	it('lists every card that says it runs, blocking ones too, for settling them on load', () => {
		const blocking = applySubtaskEvent(
			[delegateStep],
			PARENT,
			update({ status: 'running', startedAt: 50 })
		)!.steps;
		const background = applySubtaskEvent(
			[{ ...delegateStep, id: 'call_2' }],
			PARENT,
			update({ id: 'call_2', status: 'queued', background: true })
		)!.steps;
		const view = { searchSteps: background, messageSteps: { 1: blocking } };
		expect(activeSubtasks(view).sort()).toEqual(['call_1', 'call_2']);
		expect(activeBackgroundSubtasks(view)).toEqual(['call_2']);
		// Ended no earlier than it started, when the last save came first.
		const marked = markSubtasksStopped(view, ['call_1'], 10);
		expect(marked.messageSteps[1][0].subtask).toMatchObject({ status: 'stopped', endedAt: 50 });
		expect(marked.searchSteps[0].subtask?.status).toBe('queued');
	});
});
