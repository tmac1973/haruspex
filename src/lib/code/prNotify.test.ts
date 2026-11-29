import { beforeEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
	notify: vi.fn(async () => {}),
	listen: vi.fn()
}));
vi.mock('#lib/notify.ts', () => ({ notify: mocks.notify }));
vi.mock('@tauri-apps/api/event', () => ({ listen: mocks.listen }));

import {
	THROTTLE_MS,
	needsYouHandled,
	notification,
	notifyAutoFix,
	notifyPrEvent,
	resetPrNotifications,
	startPrNotifications
} from './prNotify.ts';
import type { CodeSessionPr } from '#lib/ipc/gen/CodeSessionPr.ts';
import type { PrComment } from '#lib/ipc/gen/PrComment.ts';
import type { PrEvent } from '#lib/ipc/gen/PrEvent.ts';

function row(title = 'Fix date parsing'): CodeSessionPr {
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
		auto_fix: false,
		auto_merge: false,
		snapshot: {
			pr: { repo: 'o/n', number: 214 },
			node_id: 'PR_x',
			url: 'https://github.com/o/n/pull/214',
			title,
			state: 'open',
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

const check = (name: string) => ({
	name,
	state: 'failure' as const,
	required: true,
	run_id: 1,
	job_id: 2,
	url: null
});

const comment = (author: string, body: string): PrComment => ({
	id: `https://github.com/o/n/pull/214#${author}`,
	author,
	is_bot: false,
	body,
	url: `https://github.com/o/n/pull/214#${author}`,
	created_at: '2026-11-28T12:00:00Z',
	kind: 'conversation'
});

beforeEach(() => {
	mocks.notify.mockClear();
	mocks.listen.mockReset();
	resetPrNotifications();
});

describe('notification', () => {
	it('words each event', () => {
		const r = row();
		const body = (event: PrEvent) => notification(r, event)?.body;
		expect(notification(r, { kind: 'merged' })?.title).toBe('#214 Fix date parsing');
		expect(body({ kind: 'merged' })).toBe('Merged.');
		expect(body({ kind: 'closed' })).toBe('Closed without merging.');
		expect(body({ kind: 'checks_passed', head_sha: 'abc' })).toBe('All checks passed.');
		expect(body({ kind: 'conflict', head_sha: 'abc' })).toBe('Has a merge conflict.');
		expect(body({ kind: 'checks_failed', head_sha: 'abc', checks: [check('e2e-ui')] })).toBe(
			'Failed: e2e-ui'
		);
		expect(
			body({
				kind: 'checks_failed',
				head_sha: 'abc',
				checks: [check('e2e-ui'), check('backend'), check('lint')]
			})
		).toBe('Failed: e2e-ui and 2 more');
		expect(
			body({
				kind: 'comments',
				comments: [comment('reviewer', 'Please add a test.\nAlso the docs.'), comment('bot', 'x')]
			})
		).toBe('reviewer: Please add a test. and 1 more');
	});

	it('cuts long titles and comments', () => {
		const r = row('A'.repeat(100));
		const n = notification(r, { kind: 'comments', comments: [comment('r', 'B'.repeat(200))] });
		expect(n?.title).toBe(`#214 ${'A'.repeat(59)}…`);
		expect(n?.body).toBe(`r: ${'B'.repeat(79)}…`);
	});

	it('skips empty lists', () => {
		expect(notification(row(), { kind: 'checks_failed', head_sha: 'a', checks: [] })).toBe(null);
		expect(notification(row(), { kind: 'comments', comments: [] })).toBe(null);
	});
});

describe('with Auto-fix on', () => {
	const fixing = { ...row(), auto_fix: true };
	const failed: PrEvent = { kind: 'checks_failed', head_sha: 'a', checks: [check('ci')] };

	it('leaves what it fixes to the session', () => {
		expect(needsYouHandled(fixing, failed)).toBe(true);
		expect(needsYouHandled(fixing, { kind: 'conflict', head_sha: 'a' })).toBe(true);
		expect(notification(fixing, failed)).toBe(null);
		expect(notification(fixing, { kind: 'merged' })?.body).toBe('Merged.');
	});

	it('notifies as before when it can’t push or is off', () => {
		expect(needsYouHandled({ ...fixing, can_push: false }, failed)).toBe(false);
		expect(needsYouHandled(row(), failed)).toBe(false);
	});

	it('says what Auto-fix has to say under the PR', () => {
		notifyAutoFix(row(), 'Auto-fix gave up on ci after 3 tries.');
		expect(mocks.notify).toHaveBeenCalledWith(
			'#214 Fix date parsing',
			'Auto-fix gave up on ci after 3 tries.'
		);
	});
});

describe('notifyPrEvent', () => {
	const payload = (event: PrEvent) => ({ sessionId: 's1', event, row: row() });
	const failed: PrEvent = { kind: 'checks_failed', head_sha: 'a', checks: [check('e2e-ui')] };

	it('sends one per PR and kind a minute', () => {
		notifyPrEvent(payload(failed), 1_000);
		notifyPrEvent(payload(failed), 1_000 + THROTTLE_MS - 1);
		expect(mocks.notify).toHaveBeenCalledTimes(1);
		// Another kind goes straight through.
		notifyPrEvent(payload({ kind: 'merged' }), 1_000 + 10);
		expect(mocks.notify).toHaveBeenCalledTimes(2);
		expect(mocks.notify).toHaveBeenLastCalledWith('#214 Fix date parsing', 'Merged.');
		// And the same kind again once the minute is up.
		notifyPrEvent(payload(failed), 1_000 + THROTTLE_MS);
		expect(mocks.notify).toHaveBeenCalledTimes(3);
	});

	it('keeps other sessions apart', () => {
		notifyPrEvent(payload(failed), 1_000);
		notifyPrEvent({ ...payload(failed), sessionId: 's2' }, 1_001);
		expect(mocks.notify).toHaveBeenCalledTimes(2);
	});
});

describe('startPrNotifications', () => {
	it('listens for the watcher’s events', () => {
		mocks.listen.mockResolvedValue(() => {});
		startPrNotifications();
		const [name, handler] = mocks.listen.mock.calls[0];
		expect(name).toBe('code-pr-event');
		handler({ payload: payload2() });
		expect(mocks.notify).toHaveBeenCalledWith('#214 Fix date parsing', 'All checks passed.');
	});
});

function payload2() {
	return {
		sessionId: 's1',
		event: { kind: 'checks_passed', head_sha: 'a' } as PrEvent,
		row: row()
	};
}
