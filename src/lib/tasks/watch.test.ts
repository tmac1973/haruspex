import { afterEach, describe, expect, it } from 'vitest';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { _resetTasksForTests, getTask } from '#lib/tasks/store.svelte.ts';
import type { BackgroundTask } from '#lib/tasks/types.ts';
import { watchCoreTaskChanges } from './watch.ts';

const task = (state: BackgroundTask['state']): BackgroundTask =>
	({
		id: 't1',
		kind: 'image',
		owner: 'chat:c1',
		label: 'Drawing a fox',
		state,
		follower: 'rust',
		startedMs: 1,
		noticeDelivered: false
	}) as unknown as BackgroundTask;

afterEach(() => {
	__setTransportRuntimeForTest(null);
	_resetTasksForTests();
});

describe('watchCoreTaskChanges', () => {
	it('keeps a browser’s tasks up to date from core’s events', () => {
		__setTransportRuntimeForTest('browser');
		const stop = watchCoreTaskChanges();
		__emitCoreEventForTest({ type: 'taskChanged', task: task('running') });
		expect(getTask('t1')?.state).toBe('running');
		__emitCoreEventForTest({ type: 'taskChanged', task: task('done') });
		expect(getTask('t1')?.state).toBe('done');
		stop();
		__emitCoreEventForTest({ type: 'taskChanged', task: task('failed') });
		expect(getTask('t1')?.state).toBe('done');
	});

	it('leaves the window to the registry’s own events', () => {
		__setTransportRuntimeForTest('tauri');
		const stop = watchCoreTaskChanges();
		__emitCoreEventForTest({ type: 'taskChanged', task: task('running') });
		expect(getTask('t1')).toBeUndefined();
		stop();
	});
});
