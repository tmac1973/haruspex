import { afterEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({ notify: vi.fn(async () => {}) }));
vi.mock('#lib/notify.ts', () => ({ notify: mocks.notify }));

import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import { SessionPr, resetPrListener } from '#lib/code/pr.svelte.ts';
import { resetPrNotifications } from '#lib/code/prNotify.ts';
import type { CodeSessionPr } from '#lib/ipc/gen/CodeSessionPr.ts';
import { notifyCorePrEvents, watchCorePrRows } from './prWatch.ts';

function row(merged = false): CodeSessionPr {
	return {
		session_id: 's1',
		repo: 'o/n',
		number: 214,
		url: 'https://github.com/o/n/pull/214',
		head_branch: 'fix',
		via: 'gh',
		mcp_server_id: null,
		login: 'me',
		can_push: true,
		auto_fix: true,
		auto_merge: false,
		snapshot: {
			pr: { repo: 'o/n', number: 214 },
			node_id: 'PR_x',
			url: 'https://github.com/o/n/pull/214',
			title: 'Fix date parsing',
			state: merged ? 'merged' : 'open',
			head_branch: 'fix',
			head_sha: 'abc',
			base_branch: 'main',
			mergeable: 'clean',
			checks: [],
			comments: [],
			auto_merge_enabled: false,
			is_merge_queue: false,
			merge_queue_base: false,
			author: 'me',
			fetched_at: '2026-11-28T12:00:00Z'
		},
		seen: {},
		pending: [],
		tries: {},
		quiet_since: null,
		next_poll_at: null,
		bound_at: '2026-11-28T12:00:00Z'
	};
}

afterEach(() => {
	resetPrListener();
	resetPrNotifications();
	mocks.notify.mockClear();
});

describe('watchCorePrRows', () => {
	it('redraws the session’s badge from core’s events, until stopped', () => {
		const pr = new SessionPr('s1');
		const other = new SessionPr('s2');
		const stop = watchCorePrRows();
		__emitCoreEventForTest({
			type: 'codePrChanged',
			session_id: 's1',
			row: row(),
			error: 'gh took too long.'
		});
		expect(pr.row?.auto_fix).toBe(true);
		expect(pr.error).toBe('gh took too long.');
		expect(other.row).toBe(null);

		stop();
		__emitCoreEventForTest({ type: 'codePrChanged', session_id: 's1', row: row(true) });
		expect(pr.row?.snapshot?.state).toBe('open');
	});
});

describe('notifyCorePrEvents', () => {
	it('notifies about each event core publishes', () => {
		const stop = notifyCorePrEvents();
		__emitCoreEventForTest({
			type: 'codePrEvent',
			session_id: 's1',
			event: { kind: 'merged' },
			row: row(true)
		});
		expect(mocks.notify).toHaveBeenCalledWith('#214 Fix date parsing', 'Merged.');
		stop();
	});
});
