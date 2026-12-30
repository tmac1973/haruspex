/**
 * Making an App Toolchest app for a project: the one operation the New
 * session dialog has under way, or has failed and can go on with. Rust does
 * the work (`app_toolchest::provision`) and keeps an operation until it is
 * done or given up; `deployProgress` events say how far it is.
 */
import type { DeployProvisionArgs } from '#lib/ipc/gen/DeployProvisionArgs.ts';
import type { DeployProvisioned } from '#lib/ipc/gen/DeployProvisioned.ts';
import type { DeployStep } from '#lib/ipc/gen/DeployStep.ts';
import type { CodeLocation } from '#lib/code/db.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { registerCoreEventListener } from '#lib/stores/coreEventBridge.svelte.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import { errMessage } from '#lib/utils/error.ts';
import { newId } from '#lib/utils/id.ts';

/** What to make: an app, and the project its starter code goes in. */
export type DeployOrder = Omit<DeployProvisionArgs, 'id'>;

/** How a project that is there gets its app: a new one, or the one its remote has. */
export type ExistingPlan =
	| { kind: 'make'; app: string; template: string; branch: string }
	| { kind: 'adopt'; app: string; branch: string };

/** Put in the message box once a project has an app that waits for its code. */
export const FIRST_PUSH_MESSAGE =
	'Prepare this project for App Toolchest and push it to the preview.';

export interface DeployRun {
	id: string;
	order: DeployOrder;
	state: 'running' | 'stopping' | 'failed' | 'stopped';
	step: DeployStep;
	/** What the server is doing in this step, in its own word. */
	detail: string | null;
	error: string | null;
	/** The app is on the server, and stays there. */
	appMade: boolean;
	/** Rust still has it, so it goes on where it ended. */
	kept: boolean;
}

let run = $state<DeployRun | null>(null);

/** The operation under way or waiting for a retry, or null. */
export function deployRun(): Readonly<DeployRun> | null {
	return run;
}

export function deployUnderWay(): boolean {
	return run?.state === 'running' || run?.state === 'stopping';
}

/**
 * Whether the next {@link deployProject} must be for the same order: the app
 * is made, and only this operation has its project to finish.
 */
export function deployIsFixed(): boolean {
	return !!run && run.kept && run.appMade && !run.order.open && !deployUnderWay();
}

/**
 * Make what `order` asks for, or go on with it when it is what failed last.
 * The project's folder once done; null when it failed or was stopped, which
 * {@link deployRun} tells.
 */
export async function deployProject(order: DeployOrder): Promise<CodeLocation | null> {
	if (deployUnderWay()) return null;
	const last = run;
	const again = !!last?.kept && sameOrder(last.order, order);
	if (last && !again) await giveUp(last);
	run = {
		id: again ? last.id : newId('deploy'),
		order,
		state: 'running',
		step: again ? last.step : order.open ? 'connect' : 'create',
		detail: null,
		error: null,
		appMade: again && last.appMade,
		kept: again
	};
	// The state's own proxy: writes through it are seen.
	const mine = run;
	const unlisten = registerCoreEventListener((event) => {
		if (event.type !== 'deployProgress' || event.id !== mine.id) return;
		mine.step = event.step;
		mine.detail = event.detail ?? null;
		if (event.step !== 'create' && event.step !== 'wait') mine.appMade = true;
		// Asked to stop before Rust had it.
		if (mine.state === 'stopping') void askToStop(mine);
	});
	try {
		const ended = again
			? await rpc.deploy_provision_retry({ id: mine.id })
			: await rpc.deploy_provision_start({ id: mine.id, ...order });
		return await settle(mine, ended);
	} catch (e) {
		// Refused before it began, or no longer known.
		Object.assign(mine, { state: 'failed', error: errMessage(e), kept: false, appMade: false });
		return null;
	} finally {
		unlisten();
	}
}

/**
 * Deploy the project at `at` as `plan` says. False when making the app failed
 * or was stopped, which {@link deployRun} tells; a remote that can't be taken
 * over throws why.
 */
export async function connectProject(plan: ExistingPlan, at: CodeLocation): Promise<boolean> {
	const { branch } = plan;
	const folder = { folder: at.root, wslDistro: at.wslDistro };
	if (plan.kind === 'make') {
		const { app, template } = plan;
		return !!(await deployProject({ app, template, branch, ...folder }));
	}
	const { notice } = await rpc.deploy_adopt({ ...folder, branch });
	if (notice) showToast(notice);
	return true;
}

async function settle(mine: DeployRun, ended: DeployProvisioned): Promise<CodeLocation | null> {
	const left = run?.id !== mine.id;
	if (ended.outcome === 'done') {
		const at = { root: ended.root ?? '', wslDistro: ended.wslDistro };
		if (!left) {
			run = null;
			return at;
		}
		showToast(`${mine.order.app} was finished before it could be stopped. It's in ${at.root}.`);
		return null;
	}
	Object.assign(mine, {
		state: ended.outcome === 'failed' ? 'failed' : 'stopped',
		step: ended.step ?? mine.step,
		error: ended.error,
		appMade: ended.appMade,
		kept: true
	});
	if (left) {
		await giveUp(mine);
		if (ended.appMade && !mine.order.open) showToast(appStays(mine.order.app));
	} else if (ended.outcome === 'cancelled' && !ended.appMade) {
		// Nothing is left of it.
		run = null;
		await giveUp(mine);
	}
	return null;
}

/** Stop the operation under way. {@link deployProject} answers once it has. */
export async function stopDeploy(): Promise<void> {
	if (run?.state !== 'running') return;
	run.state = 'stopping';
	await askToStop(run);
}

/**
 * Leave it: one under way is stopped, and what a failed one left half-made
 * goes. An app the server has stays there.
 */
export async function leaveDeploy(): Promise<void> {
	const mine = run;
	if (!mine) return;
	const busy = deployUnderWay();
	// First, so that the call under way knows nobody waits for it.
	run = null;
	if (!busy) return giveUp(mine);
	mine.state = 'stopping';
	await askToStop(mine);
}

/** What stopping the operation under way leaves, for the question before it. */
export function stopLeaves(r: Readonly<DeployRun> | null): string {
	if (r?.order.open) return 'No project folder is left behind.';
	if (!r?.order.name) {
		return r?.appMade
			? 'The project stays as it was. The app stays in App Toolchest.'
			: 'The project stays as it was, and there is no app.';
	}
	return r.appMade
		? 'No project folder is left behind. The app stays in App Toolchest.'
		: 'Neither the app nor a project folder is left behind.';
}

/** That the app is there though its project isn't. */
export function appStays(app: string): string {
	return `The app ${app} was created in App Toolchest.`;
}

async function askToStop(mine: DeployRun): Promise<void> {
	try {
		await rpc.deploy_provision_cancel({ id: mine.id });
	} catch (e) {
		showToast(`Couldn't stop it: ${errMessage(e)}`);
	}
}

/** Tell Rust there will be no retry: it cleans up. */
async function giveUp(mine: DeployRun): Promise<void> {
	if (!mine.kept) return;
	mine.kept = false;
	await rpc.deploy_provision_cancel({ id: mine.id }).catch(() => {});
}

function sameOrder(a: DeployOrder, b: DeployOrder): boolean {
	return (
		a.app === b.app &&
		a.template === b.template &&
		a.folder === b.folder &&
		!!a.open === !!b.open &&
		(a.name ?? null) === (b.name ?? null) &&
		(a.branch ?? null) === (b.branch ?? null) &&
		(a.wslDistro ?? null) === (b.wslDistro ?? null)
	);
}
