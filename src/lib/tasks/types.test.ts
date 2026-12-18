import { describe, expect, it } from 'vitest';
import { renderFileUrl, renderResult, type BackgroundTask } from './types.ts';

describe('renderFileUrl', () => {
	it('names the task, escaped, under the owner API', () => {
		expect(renderFileUrl('abc-123')).toBe('/api/v1/task/abc-123/file');
		expect(renderFileUrl('a/b?c')).toBe('/api/v1/task/a%2Fb%3Fc/file');
	});
});

describe('renderResult', () => {
	const task = (over: Partial<BackgroundTask>): BackgroundTask =>
		({
			id: 't1',
			kind: 'video_render',
			state: 'done',
			result: { path: 'ep1/renders/a.mp4', absPath: '/w/ep1/renders/a.mp4', check: null },
			...over
		}) as BackgroundTask;

	it('is the result of a finished render only', () => {
		expect(renderResult(task({}))?.path).toBe('ep1/renders/a.mp4');
		expect(renderResult(task({ state: 'running' }))).toBeNull();
		expect(renderResult(task({ kind: 'video_gen' as BackgroundTask['kind'] }))).toBeNull();
	});
});
