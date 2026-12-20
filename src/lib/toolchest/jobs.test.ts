import { describe, it, expect, vi, beforeEach } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { invokeRouter } from '#lib/testing/invoke.ts';
import { dropJob } from './jobs';

vi.mock('#lib/utils/async.ts', () => ({ sleep: () => Promise.resolve() }));

const cfg = { baseUrl: 'http://box:3000', apiKey: '' };
const PATH = '/v1/sound/jobs/j1';
const GONE = { kind: 'rejected', status: 404, body: '{}' };

/** Route `toolchest_json` to `answer`, keeping each call's method in order. */
function serve(answer: (method: string) => unknown): string[] {
	const calls: string[] = [];
	vi.mocked(invoke).mockImplementation(
		invokeRouter({
			toolchest_json: (args) => {
				const method = (args as { call: { method: string } }).call.method;
				calls.push(method);
				return answer(method);
			}
		})
	);
	return calls;
}

/**
 * A job as toolchest keeps one: `DELETE` cancels it while it runs (it takes
 * `stopping` more polls to end), and deletes it once it has ended.
 */
function serveJob(stopping: number): string[] {
	let state: 'running' | 'cancelling' | 'cancelled' | 'gone' = 'running';
	let left = stopping;
	return serve((method) => {
		if (state === 'gone') throw GONE;
		if (method === 'DELETE') {
			if (state === 'running') state = 'cancelling';
			else if (state === 'cancelled') state = 'gone';
			return null;
		}
		if (state === 'cancelling') {
			if (left === 0) state = 'cancelled';
			else left--;
		}
		return { id: 'j1', status: state === 'cancelling' ? 'running' : state };
	});
}

beforeEach(() => vi.mocked(invoke).mockReset());

describe('dropJob', () => {
	it('cancels a job in flight, then deletes it once it has ended', async () => {
		const calls = serveJob(2);
		await dropJob(cfg, PATH, 0);
		expect(calls).toEqual(['DELETE', 'GET', 'DELETE', 'GET', 'DELETE', 'GET', 'DELETE', 'GET']);
	});

	it('leaves a job the server keeps after a second DELETE', async () => {
		const calls = serve((method) =>
			method === 'DELETE' ? null : { id: 'j1', status: 'cancelled' }
		);
		await dropJob(cfg, PATH, 0);
		expect(calls).toEqual(['DELETE', 'GET', 'DELETE', 'GET']);
	});

	it('stops at a DELETE the server refuses, and never rejects', async () => {
		const calls = serve(() => {
			throw GONE;
		});
		await expect(dropJob(cfg, PATH, 0)).resolves.toBeUndefined();
		expect(calls).toEqual(['DELETE']);
	});
});
