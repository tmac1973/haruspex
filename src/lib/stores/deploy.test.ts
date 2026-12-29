import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { DeployProvisioned } from '#lib/ipc/gen/DeployProvisioned.ts';

const rpc = vi.hoisted(() => ({
	deploy_provision_start: vi.fn(),
	deploy_provision_retry: vi.fn(),
	deploy_provision_cancel: vi.fn(async () => {})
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
	deployIsFixed,
	deployProject,
	deployRun,
	deployUnderWay,
	leaveDeploy,
	stopDeploy
} from './deploy.svelte.ts';

const order = { app: 'game', template: 'static', folder: '/projects', name: 'Game' };

function ended(over: Partial<DeployProvisioned>): DeployProvisioned {
	return {
		outcome: 'failed',
		step: 'create',
		error: null,
		appMade: false,
		root: null,
		wslDistro: null,
		target: null,
		...over
	};
}
const done = ended({ outcome: 'done', step: null, appMade: true, root: '/projects/Game' });

/** The answer to the next start or retry, given later. */
function later(call: typeof rpc.deploy_provision_start) {
	let answer!: (v: DeployProvisioned) => void;
	call.mockReturnValueOnce(new Promise((r) => (answer = r)));
	return (v: DeployProvisioned) => answer(v);
}
function progress(step: string, detail?: string, id = deployRun()?.id) {
	for (const l of bridge.listeners) l({ type: 'deployProgress', id, app: 'game', step, detail });
}

beforeEach(async () => {
	await leaveDeploy();
	vi.resetAllMocks();
	rpc.deploy_provision_cancel.mockResolvedValue(undefined);
});

describe('deployProject', () => {
	it('follows its own progress and gives the folder', async () => {
		const answer = later(rpc.deploy_provision_start);
		const making = deployProject(order);
		expect(deployUnderWay()).toBe(true);
		progress('wait', 'npm_install');
		expect(deployRun()).toMatchObject({ step: 'wait', detail: 'npm_install', appMade: false });
		progress('save', undefined, 'another');
		expect(deployRun()?.step).toBe('wait');
		progress('repository');
		expect(deployRun()).toMatchObject({ step: 'repository', detail: null, appMade: true });
		// One at a time.
		expect(await deployProject(order)).toBeNull();
		answer(done);
		expect(await making).toEqual({ root: '/projects/Game', wslDistro: null });
		expect(deployRun()).toBeNull();
		expect(bridge.listeners.size).toBe(0);
		expect(rpc.deploy_provision_cancel).not.toHaveBeenCalled();
	});

	it('goes on with the same order after a failure', async () => {
		rpc.deploy_provision_start.mockResolvedValueOnce(
			ended({ step: 'connect', error: 'No answer.', appMade: true })
		);
		expect(await deployProject(order)).toBeNull();
		const { id } = deployRun()!;
		expect(deployRun()).toMatchObject({ state: 'failed', error: 'No answer.', appMade: true });
		expect(deployIsFixed()).toBe(true);
		rpc.deploy_provision_retry.mockResolvedValueOnce(done);
		expect(await deployProject({ ...order })).toMatchObject({ root: '/projects/Game' });
		expect(rpc.deploy_provision_retry).toHaveBeenCalledWith({ id });
		expect(rpc.deploy_provision_start).toHaveBeenCalledTimes(1);
	});

	it('gives up the failed one for another order', async () => {
		rpc.deploy_provision_start.mockResolvedValueOnce(ended({ error: 'The name is taken.' }));
		await deployProject(order);
		const { id } = deployRun()!;
		expect(deployIsFixed()).toBe(false);
		rpc.deploy_provision_start.mockResolvedValueOnce(done);
		await deployProject({ ...order, app: 'game-2' });
		expect(rpc.deploy_provision_cancel).toHaveBeenCalledWith({ id });
		expect(rpc.deploy_provision_start).toHaveBeenLastCalledWith(
			expect.objectContaining({ app: 'game-2' })
		);
		expect(rpc.deploy_provision_retry).not.toHaveBeenCalled();
	});

	it('starts afresh when it was refused before it began', async () => {
		rpc.deploy_provision_start.mockRejectedValueOnce(new Error("'Game' is already there"));
		expect(await deployProject(order)).toBeNull();
		expect(deployRun()).toMatchObject({ state: 'failed', error: "'Game' is already there" });
		rpc.deploy_provision_start.mockResolvedValueOnce(done);
		await deployProject(order);
		expect(rpc.deploy_provision_retry).not.toHaveBeenCalled();
		// There was nothing to give up.
		expect(rpc.deploy_provision_cancel).not.toHaveBeenCalled();
	});
});

describe('stopping', () => {
	it('leaves nothing when the app was not made yet', async () => {
		const answer = later(rpc.deploy_provision_start);
		const making = deployProject(order);
		const { id } = deployRun()!;
		await stopDeploy();
		expect(deployRun()?.state).toBe('stopping');
		expect(rpc.deploy_provision_cancel).toHaveBeenCalledTimes(1);
		// Rust had not heard of it at the time: asked again once it has.
		progress('create');
		expect(rpc.deploy_provision_cancel).toHaveBeenCalledTimes(2);
		answer(ended({ outcome: 'cancelled' }));
		expect(await making).toBeNull();
		expect(deployRun()).toBeNull();
		expect(rpc.deploy_provision_cancel).toHaveBeenLastCalledWith({ id });
		expect(rpc.deploy_provision_cancel).toHaveBeenCalledTimes(3);
	});

	it('keeps one whose app is made, to go on with', async () => {
		const answer = later(rpc.deploy_provision_start);
		const making = deployProject(order);
		await stopDeploy();
		answer(ended({ outcome: 'cancelled', step: 'connect', appMade: true }));
		await making;
		expect(deployRun()).toMatchObject({ state: 'stopped', appMade: true });
		expect(deployIsFixed()).toBe(true);
	});

	it.each([
		[ended({ outcome: 'cancelled' }), null, 2],
		[ended({ outcome: 'cancelled', step: 'connect', appMade: true }), 'was created', 2],
		[done, "It's in /projects/Game", 1]
	])('cleans up behind a closed dialog, and says what stays', async (end, says, asked) => {
		const answer = later(rpc.deploy_provision_start);
		const making = deployProject(order);
		await leaveDeploy();
		expect(deployRun()).toBeNull();
		answer(end);
		expect(await making).toBeNull();
		expect(rpc.deploy_provision_cancel).toHaveBeenCalledTimes(asked);
		if (says) expect(showToast).toHaveBeenCalledWith(expect.stringContaining(says));
		else expect(showToast).not.toHaveBeenCalled();
	});

	it('gives up a failed one when the dialog closes', async () => {
		rpc.deploy_provision_start.mockResolvedValueOnce(ended({ step: 'save', appMade: true }));
		await deployProject(order);
		const { id } = deployRun()!;
		await leaveDeploy();
		expect(rpc.deploy_provision_cancel).toHaveBeenCalledWith({ id });
		expect(deployRun()).toBeNull();
	});
});
