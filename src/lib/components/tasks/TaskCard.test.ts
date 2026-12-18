import { invoke } from '@tauri-apps/api/core';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({}, async (): Promise<unknown> => null)
);
vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);

import TaskCard from './TaskCard.svelte';
import { _resetTasksForTests, upsertTask } from '#lib/tasks/store.svelte.ts';
import type { BackgroundTask } from '#lib/tasks/types.ts';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';

function task(over: Partial<BackgroundTask> = {}): BackgroundTask {
	return {
		id: 't1',
		kind: 'video_render',
		owner: 'chat:c1',
		label: 'Rendering ep1',
		state: 'running',
		follower: 'rust',
		percent: null,
		etaSecs: null,
		phase: null,
		queuePosition: null,
		spec: {},
		handle: null,
		result: null,
		error: null,
		logTail: null,
		startedMs: 1,
		endedMs: null,
		noticeDelivered: false,
		...over
	};
}

const card = () => render(TaskCard, { taskId: 't1', label: 'Rendering ep1' });

beforeEach(() => {
	_resetTasksForTests();
	vi.mocked(invoke).mockReset();
	vi.mocked(invoke).mockResolvedValue(null);
});

describe('TaskCard', () => {
	it('says a pending task is waiting, with Cancel', () => {
		upsertTask(task({ state: 'pending' }));
		card();
		screen.getByText('Waiting to start');
		screen.getByRole('button', { name: 'Cancel' });
	});

	it('shows how far a running task has got, and cancels it without asking', async () => {
		upsertTask(task({ percent: 42, phase: 'encoding', etaSecs: 90 }));
		const { container } = card();
		screen.getByText(/42%, encoding · 1:30 left/);
		expect(container.querySelector('progress')?.getAttribute('value')).toBe('42');
		await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
		expect(invoke).toHaveBeenCalledWith('task_cancel', { id: 't1' });
	});

	it('shows an unknown amount of progress, and a place in the queue', () => {
		upsertTask(task({ queuePosition: 3 }));
		const { container } = card();
		screen.getByText("3rd in the server's queue");
		expect(container.querySelector('progress')?.hasAttribute('value')).toBe(false);
	});

	it('shows a finished render with Open and Show in folder', async () => {
		upsertTask(
			task({
				state: 'done',
				result: { path: 'ep1/renders/a.mp4', absPath: '/v/ep1/renders/a.mp4', check: null }
			})
		);
		card();
		screen.getByText('ep1/renders/a.mp4');
		await fireEvent.click(screen.getByRole('button', { name: 'Show in folder' }));
		expect(invoke).toHaveBeenCalledWith('task_open', { id: 't1', folder: true });
	});

	it("shows a finished render in a browser without trying the window's player", async () => {
		__setTransportRuntimeForTest('browser');
		try {
			upsertTask(
				task({
					state: 'done',
					result: { path: 'ep1/renders/a.mp4', absPath: '/v/ep1/renders/a.mp4', check: null }
				})
			);
			card();
			screen.getByText('ep1/renders/a.mp4');
			await Promise.resolve();
			expect(invoke).not.toHaveBeenCalled();
			expect(screen.queryByText(/Can't play it here/)).toBeNull();
			expect(screen.queryByRole('button', { name: 'Show in folder' })).toBeNull();
		} finally {
			__setTransportRuntimeForTest(null);
		}
	});

	it('shows a finished picture, which opens in the viewer', async () => {
		const hash = 'd'.repeat(64);
		upsertTask(
			task({
				kind: 'image',
				state: 'done',
				result: { op: 'draw', hash, width: 1024, height: 768, alt: 'a fox', saved: null }
			})
		);
		const opened = vi.fn();
		document.addEventListener('hsp-view-image', opened);
		card();
		await fireEvent.click(screen.getByRole('button', { name: 'a fox' }));
		document.removeEventListener('hsp-view-image', opened);
		expect((opened.mock.calls[0][0] as CustomEvent).detail).toEqual({
			src: `haruspex-img://localhost/${hash}`,
			alt: 'a fox'
		});
		screen.getByText('1024×768');
	});

	it('plays a finished song, and says where it was saved', () => {
		upsertTask(
			task({
				kind: 'music',
				state: 'done',
				result: { hash: 'd'.repeat(64), title: 'Rain', saved: 'Wrote rain.mp3.' }
			})
		);
		card();
		screen.getByText('Rain');
		screen.getByText('Wrote rain.mp3.');
	});

	it('steps aside under a folded step once a song, picture or clip is done', () => {
		upsertTask(
			task({
				kind: 'music',
				state: 'done',
				result: { hash: 'd'.repeat(64), title: 'Rain', saved: 'Wrote rain.mp3.' }
			})
		);
		const { container } = render(TaskCard, { taskId: 't1', label: 'Rain', folded: true });
		expect(container.querySelector('.task-card')).toBeNull();
	});

	it('keeps a running task and a finished render on screen under a folded step', () => {
		upsertTask(task({ kind: 'music', percent: 10 }));
		const { unmount } = render(TaskCard, { taskId: 't1', label: 'Rain', folded: true });
		screen.getByRole('button', { name: 'Cancel' });
		unmount();
		upsertTask(
			task({
				state: 'done',
				result: { path: 'ep1/renders/a.mp4', absPath: '/v/ep1/renders/a.mp4', check: null }
			})
		);
		render(TaskCard, { taskId: 't1', label: 'Rendering ep1', folded: true });
		screen.getByText('ep1/renders/a.mp4');
	});

	it('shows why it failed, with its output behind a disclosure', () => {
		upsertTask(task({ state: 'failed', error: 'melt stopped', logTail: 'boom' }));
		const { container } = card();
		screen.getByText('melt stopped');
		const details = container.querySelector('details')!;
		expect(details.open).toBe(false);
		expect(details.textContent).toContain('boom');
	});

	it('says a task the registry no longer keeps is gone', async () => {
		vi.mocked(invoke).mockResolvedValue([]);
		card();
		await waitFor(() => screen.getByText('Task no longer available.'));
		screen.getByText('Rendering ep1');
	});
});
