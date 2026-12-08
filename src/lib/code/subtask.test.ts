import { describe, expect, it } from 'vitest';
import type { SubtaskCard } from '#lib/ipc/gen/SubtaskCard.ts';
import { buildSubtaskNotification, isSubtaskNotification } from './subtaskNotice.ts';
import {
	latestPictureOnly,
	stepPicture,
	subtaskActive,
	subtaskParent,
	withCard
} from './subtask.ts';

const card: SubtaskCard = {
	id: 'call_1',
	session: 'code-1#subtask-0123456789ab',
	label: 'l',
	task: 't',
	mode: 'read',
	status: 'running',
	report: null,
	error: null,
	startedAt: 1,
	endedAt: null,
	background: false,
	ownModel: false
};

describe('subtaskParent', () => {
	it('finds the parent of a subtask’s session, and nothing for others', () => {
		expect(subtaskParent('code-1#subtask-0123456789ab')).toBe('code-1');
		expect(subtaskParent('code-1')).toBeNull();
		expect(subtaskParent('#subtask-x')).toBeNull();
	});
});

describe('withCard', () => {
	it('takes the head from core and keeps the steps and tokens it had', () => {
		const prev = {
			...withCard(undefined, card),
			steps: [{ id: 's', toolName: 'x', query: 'q', status: 'done' as const }],
			tokens: 7
		};
		const next = withCard(prev, { ...card, status: 'done', report: 'r', endedAt: 2 });
		expect(next).toMatchObject({ status: 'done', report: 'r', endedAt: 2, tokens: 7 });
		expect(next.steps).toBe(prev.steps);
		expect('tokens' in withCard(undefined, card)).toBe(false);
	});

	it('takes the 3D delegate’s own model and final sheet from core', () => {
		const s = withCard(undefined, {
			...card,
			mode: 'write',
			ownModel: true,
			sheet: 'data:image/png;base64,QQ'
		});
		expect(s).toMatchObject({ ownModel: true, sheet: 'data:image/png;base64,QQ' });
		const plain = withCard(undefined, card);
		expect('ownModel' in plain).toBe(false);
		expect('sheet' in plain).toBe(false);
	});

	it('takes a writer’s changes from core, and nothing it doesn’t know', () => {
		const s = withCard(undefined, {
			...card,
			mode: 'write',
			status: 'approval',
			apply: { status: 'conflict', files: ['a.ts'], worktree: '/w' }
		});
		expect(s).toMatchObject({ mode: 'write', status: 'approval' });
		expect(subtaskActive(s)).toBe(true);
		expect(s.apply).toEqual({ status: 'conflict', files: ['a.ts'], worktree: '/w' });
		expect(withCard(undefined, { ...card, apply: { status: 'odd', files: [] } }).apply).toBe(
			undefined
		);
	});

	it('reads an unknown status as running and an unknown mode as read', () => {
		const s = withCard(undefined, { ...card, status: 'weird', mode: 'odd' });
		expect(s.status).toBe('running');
		expect(s.mode).toBe('read');
		expect(subtaskActive(s)).toBe(true);
		expect(subtaskActive({ ...s, status: 'stopped' })).toBe(false);
	});
});

describe('latestPictureOnly', () => {
	it('keeps the newest thumbnail only', () => {
		const out = latestPictureOnly([
			{ id: 'a', toolName: 'x', query: 'q', status: 'done' as const, thumbDataUrl: 'A' },
			{ id: 'b', toolName: 'x', query: 'q', status: 'done' as const, thumbDataUrl: 'B' },
			{ id: 'c', toolName: 'x', query: 'q', status: 'done' as const }
		]);
		expect(out.map((s) => s.thumbDataUrl ?? null)).toEqual([null, 'B', null]);
	});

	it('treats core’s image artifacts as pictures, and keeps other artifacts', () => {
		const img = (d: string) => ({ kind: 'image' as const, mime: 'image/png', dataUrl: d });
		const task = { kind: 'task' as const, taskId: 't', label: 'l' };
		const out = latestPictureOnly([
			{ id: 'a', toolName: 'x', query: 'q', status: 'done' as const, artifacts: [img('A'), task] },
			{ id: 'b', toolName: 'x', query: 'q', status: 'done' as const, artifacts: [img('B')] }
		]);
		expect(out[0].artifacts).toEqual([task]);
		expect(stepPicture(out[1])).toBe('B');
		expect(stepPicture(out[0])).toBeNull();
	});
});

describe('buildSubtaskNotification', () => {
	it('opens with the fixed line the transcript knows it by', () => {
		const one = buildSubtaskNotification(['Subtask "a" (done):\n\nr']);
		expect(one).toBe(
			'A subtask you started in the background has finished.\n\nSubtask "a" (done):\n\nr'
		);
		expect(isSubtaskNotification(one)).toBe(true);
		const two = buildSubtaskNotification(['x', 'y']);
		expect(two.startsWith('2 subtasks you started in the background have finished.')).toBe(true);
		expect(isSubtaskNotification(two)).toBe(true);
	});
});
