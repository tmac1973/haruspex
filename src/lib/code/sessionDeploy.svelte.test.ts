import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { DeployState } from '#lib/ipc/gen/DeployState.ts';

const rpc = vi.hoisted(() => ({
	deploy_state: vi.fn(),
	deploy_publish: vi.fn(),
	deploy_publish_cancel: vi.fn(async () => {}),
	deploy_push: vi.fn(),
	deploy_reconnect: vi.fn(),
	deploy_target_forget: vi.fn()
}));
vi.mock('#lib/ipc/rpc.ts', () => ({ rpc }));
const bridge = vi.hoisted(() => ({ listeners: new Set<(e: unknown) => void>() }));
vi.mock('#lib/stores/coreEventBridge.svelte.ts', () => ({
	registerCoreEventListener: (l: (e: unknown) => void) => {
		bridge.listeners.add(l);
		return () => bridge.listeners.delete(l);
	}
}));
const showToast = vi.hoisted(() => vi.fn());
vi.mock('#lib/stores/toasts.svelte.ts', () => ({ showToast }));

import {
	fixPushRequest,
	fixRequest,
	leftOut,
	publishBlocked,
	pushBlocked,
	SessionDeploy,
	standing,
	standingWords,
	type DeployPublish
} from './sessionDeploy.svelte.ts';
import { addToDraftOf } from './draft.ts';
import type { Prefill } from './fork.ts';

const A = { id: 'a'.repeat(40), subject: 'add a' };
const B = { id: 'b'.repeat(40), subject: null };

function state(over: Partial<DeployState> = {}): DeployState {
	return {
		target: { app: 'game', branch: 'main', liveUrl: 'http://game.localhost' },
		appPage: null,
		problem: null,
		detail: null,
		sync: 'synced',
		preview: A,
		live: B,
		unpushed: 0,
		uncommitted: 0,
		...over
	} as DeployState;
}

describe('how it stands', () => {
	it.each([
		['ahead', {}],
		['current', { live: A }],
		['unpublished', { live: null }],
		['empty', { preview: null, live: null, sync: 'waiting_for_first_push' }],
		['syncing', { sync: 'syncing' }],
		['failed', { sync: 'failed' }],
		['stopped', { sync: null, detail: "App 'game' is hibernating." }],
		['unreachable', { problem: 'offline', preview: null, live: null, sync: null }]
	] as const)('%s', (want, over) => {
		const s = state(over as Partial<DeployState>);
		expect(standing(s)).toBe(want);
		const may = want === 'ahead' || want === 'unpublished';
		expect(publishBlocked(s, false)).toBe(may ? null : standingWords(s));
		expect(publishBlocked(s, true)).toContain('read-only');
	});

	it('waits for the first push of an empty app', () => {
		const s = state({ preview: null, live: null, sync: 'waiting_for_first_push' });
		expect(standingWords(s)).toBe('Waiting for first push');
	});

	it("says the server's own reason when it has one", () => {
		expect(standingWords(state({ problem: 'refused', detail: 'No.' }))).toBe('No.');
		expect(standingWords(state({ sync: null, detail: 'It sleeps.' }))).toBe('It sleeps.');
		expect(standingWords(state({ problem: 'refused' }))).toBe('App Toolchest refused.');
	});

	it('names the work that stays behind', () => {
		expect(leftOut(state())).toEqual([]);
		expect(leftOut(state({ unpushed: null }))).toEqual([]);
		expect(leftOut(state({ unpushed: 1, uncommitted: 2 }))).toEqual([
			'1 commit on main not on the preview',
			'2 files with uncommitted changes'
		]);
	});
});

describe('asking the agent to fix it', () => {
	const failed = (logTail: string | null) =>
		({ app: 'game', commit: A, error: 'The build failed.', logTail }) as DeployPublish;

	it('holds the error and the end of the log', () => {
		const text = fixRequest(failed(`${'x'.repeat(5000)}\noops\n`));
		expect(text).toContain('commit aaaaaaaaaa of game failed: The build failed.');
		expect(text).toContain('oops\n```');
		expect(text.length).toBeLessThan(4300);
		expect(fixRequest(failed(null))).not.toContain('```');
	});

	it('keeps a log with fences in one block', () => {
		expect(fixRequest(failed('```js\nx'))).toContain('````\n```js\nx\n````');
	});

	it('goes after what is typed', () => {
		const session = {
			prefill: null as Prefill | null,
			readDraft: (): Prefill | null => ({ text: 'mine \n', images: ['i'] })
		};
		addToDraftOf(session, 'fix');
		expect(session.prefill).toEqual({ text: 'mine\n\nfix', images: ['i'] });
		session.readDraft = () => null;
		session.prefill = null;
		addToDraftOf(session, 'fix');
		expect(session.prefill).toEqual({ text: 'fix', images: [] });
	});
});

describe('SessionDeploy', () => {
	beforeEach(() => {
		vi.resetAllMocks();
		rpc.deploy_state.mockResolvedValue(state());
		rpc.deploy_publish_cancel.mockResolvedValue(undefined);
	});

	it('looks once more for calls that come while it looks', async () => {
		const d = new SessionDeploy({ id: 's1' });
		await Promise.all([d.refresh(), d.refresh(), d.refresh()]);
		expect(rpc.deploy_state).toHaveBeenCalledTimes(2);
		expect(rpc.deploy_state).toHaveBeenCalledWith({ sessionId: 's1' });
		expect(d.reads).toBe(1);
	});

	it('keeps what it knew when a look fails', async () => {
		const d = new SessionDeploy({ id: 's1' });
		await d.refresh();
		rpc.deploy_state.mockRejectedValueOnce(new Error('gone'));
		await d.refresh();
		expect(d.state?.target.app).toBe('game');
	});

	async function publishing(watched: boolean) {
		const d = new SessionDeploy({ id: 's1' });
		await d.refresh();
		d.watched = watched;
		let answer!: (v: unknown) => void;
		rpc.deploy_publish.mockReturnValueOnce(new Promise((r) => (answer = r)));
		const done = d.publish(A);
		return {
			d,
			end: async (outcome: string, error: string | null = null) => {
				answer({ outcome, error, logTail: null });
				await done;
			}
		};
	}

	it('publishes the commit it is given and follows its steps', async () => {
		const { d, end } = await publishing(true);
		const id = d.publishing!.id;
		expect(rpc.deploy_publish).toHaveBeenCalledWith({ id, sessionId: 's1', commit: A.id });
		for (const l of bridge.listeners) {
			l({ type: 'deployPublishing', id: 'other', app: 'game', step: 'no' });
			l({ type: 'deployPublishing', id, app: 'game', step: 'build' });
		}
		expect(d.publishing?.step).toBe('build');
		await d.publish(B);
		expect(rpc.deploy_publish).toHaveBeenCalledTimes(1);
		await end('done');
		expect(d.publishing?.state).toBe('done');
		expect(showToast).not.toHaveBeenCalled();
		expect(rpc.deploy_state).toHaveBeenCalledTimes(2);
		expect(bridge.listeners.size).toBe(0);
	});

	it('says how it ended when its dialog is closed, and keeps a failure', async () => {
		const one = await publishing(false);
		await one.end('done');
		expect(showToast).toHaveBeenCalledWith('game is live.', { kind: 'success' });
		expect(one.d.publishing).toBeNull();
		const two = await publishing(false);
		await two.end('failed', 'The build failed.');
		expect(showToast).toHaveBeenLastCalledWith("Couldn't publish game: The build failed.", {
			kind: 'error'
		});
		expect(two.d.publishing?.state).toBe('failed');
	});

	it('cancels by id', async () => {
		const { d, end } = await publishing(true);
		await d.cancelPublish();
		expect(rpc.deploy_publish_cancel).toHaveBeenCalledWith({ id: d.publishing!.id });
		expect(d.publishing?.state).toBe('stopping');
		// Rust had not heard of it yet: asked again once it tells a step.
		for (const l of bridge.listeners) {
			l({ type: 'deployPublishing', id: d.publishing!.id, app: 'game', step: 'build' });
		}
		expect(rpc.deploy_publish_cancel).toHaveBeenCalledTimes(2);
		d.clearPublish();
		expect(d.publishing).not.toBeNull();
		await end('cancelled');
		expect(d.publishing?.state).toBe('cancelled');
	});
});

describe('pushing', () => {
	const ended = {
		outcome: 'done',
		commit: A,
		new: true,
		question: null,
		error: null,
		logTail: null
	};

	async function opened() {
		rpc.deploy_state.mockResolvedValue(state({ uncommitted: 1 }));
		const deploy = new SessionDeploy({ id: 's1' });
		await deploy.refresh();
		return deploy;
	}

	it('is offered while the project has something the preview lacks', () => {
		expect(pushBlocked(state(), false)).toBe('The preview has everything.');
		expect(pushBlocked(state({ uncommitted: 1 }), false)).toBeNull();
		expect(pushBlocked(state({ unpushed: 2 }), false)).toBeNull();
		expect(pushBlocked(state({ preview: null, unpushed: null }), false)).toBeNull();
		expect(pushBlocked(state({ uncommitted: 1 }), true)).toContain('read-only');
		expect(pushBlocked(state({ uncommitted: 1, problem: 'offline' }), false)).toContain('answer');
	});

	it('keeps how it ended for its dialog, and looks at the app again', async () => {
		const deploy = await opened();
		deploy.watched = true;
		rpc.deploy_push.mockResolvedValueOnce(ended);
		const reads = deploy.reads;
		await deploy.push({ message: 'm', files: ['a'] });
		expect(rpc.deploy_push).toHaveBeenLastCalledWith({
			sessionId: 's1',
			message: 'm',
			files: ['a']
		});
		expect(deploy.pushing).toMatchObject({ state: 'done', commit: A, fresh: true });
		expect(deploy.reads).toBe(reads + 1);
		deploy.clearPush();
		expect(deploy.pushing).toBeNull();
	});

	it('tells in a toast how one ended whose dialog was closed', async () => {
		const deploy = await opened();
		rpc.deploy_push.mockResolvedValueOnce(ended);
		await deploy.push({ message: 'm' });
		expect(showToast).toHaveBeenLastCalledWith("game's preview is up to date.", {
			kind: 'success'
		});
		expect(deploy.pushing).toBeNull();

		rpc.deploy_push.mockResolvedValueOnce({ ...ended, outcome: 'ask', question: 'changes data' });
		await deploy.push({ message: 'm' });
		expect(showToast).toHaveBeenLastCalledWith('Pushing game needs your answer.');
		expect(deploy.pushing?.state).toBe('ask');

		rpc.deploy_push.mockRejectedValueOnce(new Error('.env looks like a secret'));
		await deploy.push({ message: 'm' });
		expect(showToast).toHaveBeenLastCalledWith("Couldn't push game: .env looks like a secret", {
			kind: 'error'
		});
		expect(deploy.pushing?.state).toBe('refused');
	});

	it("asks the agent to fix what the preview couldn't take", async () => {
		const deploy = await opened();
		deploy.watched = true;
		const failed = { ...ended, outcome: 'failed', error: 'npm ci failed', logTail: 'ERR' };
		rpc.deploy_push.mockResolvedValueOnce(failed);
		await deploy.push({ message: 'm' });
		const text = fixPushRequest(deploy.pushing!);
		expect(text).toContain("Commit aaaaaaaaaa didn't reach the preview of game: npm ci failed");
		expect(text).toContain('```\nERR\n```');
	});
});
