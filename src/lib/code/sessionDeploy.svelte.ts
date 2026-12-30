/**
 * Where a Code session's project deploys: the App Toolchest app, how its
 * preview and live site stand, and publishing one to the other. Rust reads
 * and does it (services' `app_toolchest::publish`); nothing polls. The
 * header's `DeployChip` asks for a fresh look when one is due.
 */
import type { DeployCommit } from '#lib/ipc/gen/DeployCommit.ts';
import type { DeployProblem } from '#lib/ipc/gen/DeployProblem.ts';
import type { DeployState } from '#lib/ipc/gen/DeployState.ts';
import { logDebug } from '#lib/debugLog.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { registerCoreEventListener } from '#lib/stores/coreEventBridge.svelte.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import { errMessage } from '#lib/utils/error.ts';
import { newId } from '#lib/utils/id.ts';

/** What the chip's dot says. */
export type DeployStanding =
	'current' | 'ahead' | 'unpublished' | 'empty' | 'syncing' | 'failed' | 'stopped' | 'unreachable';

export function standing(s: DeployState): DeployStanding {
	if (s.problem) return 'unreachable';
	if (s.sync === 'syncing') return 'syncing';
	if (s.sync === 'failed') return 'failed';
	if (!s.preview) return 'empty';
	if (!s.sync) return 'stopped';
	if (!s.live) return 'unpublished';
	return s.live.id === s.preview.id ? 'current' : 'ahead';
}

const STANDING_WORDS: Record<Exclude<DeployStanding, 'unreachable'>, string> = {
	current: 'The preview is live',
	ahead: "The preview isn't live yet",
	unpublished: 'Never published',
	empty: 'Waiting for first push',
	syncing: 'The preview is updating',
	failed: "The last push didn't reach the preview",
	stopped: "The app isn't running"
};

const PROBLEM_WORDS: Record<DeployProblem, string> = {
	not_connected: 'Connect App Toolchest in Settings → Code first.',
	reconnect: 'App Toolchest was connected again. Reconnect this project.',
	offline: "App Toolchest doesn't answer.",
	sign_in: 'Sign in to App Toolchest in Settings → Code.',
	no_grant: 'Haruspex may not use this app, or it was deleted.',
	refused: 'App Toolchest refused.'
};

/** How it stands, in a sentence. */
export function standingWords(s: DeployState): string {
	if (s.problem) {
		return s.problem === 'refused' && s.detail ? s.detail : PROBLEM_WORDS[s.problem];
	}
	const now = standing(s) as Exclude<DeployStanding, 'unreachable'>;
	return now === 'stopped' && s.detail ? s.detail : STANDING_WORDS[now];
}

/** Why the preview can't be published now, or null. */
export function publishBlocked(s: DeployState, readOnly: boolean): string | null {
	if (readOnly) return "A read-only session can't publish.";
	const now = standing(s);
	return now === 'ahead' || now === 'unpublished' ? null : standingWords(s);
}

/** Why the project can't be pushed now, or null. */
export function pushBlocked(s: DeployState, readOnly: boolean): string | null {
	if (readOnly) return "A read-only session can't push.";
	if (s.problem) return standingWords(s);
	// No count: the app is empty, or has commits the project doesn't.
	if (s.uncommitted || s.unpushed !== 0) return null;
	return 'The preview has everything.';
}

/** What won't go live: the project's work that the preview doesn't have. */
export function leftOut(s: DeployState): string[] {
	const many = (n: number, one: string, more: string) => `${n} ${n === 1 ? one : more}`;
	const out: string[] = [];
	if (s.unpushed) {
		out.push(`${many(s.unpushed, 'commit', 'commits')} on ${s.target.branch} not on the preview`);
	}
	if (s.uncommitted) out.push(`${many(s.uncommitted, 'file', 'files')} with uncommitted changes`);
	return out;
}

export function shortCommit(id: string): string {
	return id.slice(0, 10);
}

/** The most of a build log that goes in a message; its end says what failed. */
const LOG_CHARS = 4000;

/** The message that asks the agent to fix a failed publish. */
export function fixRequest(p: DeployPublish): string {
	return withLog(
		`Publishing commit ${shortCommit(p.commit.id)} of ${p.app} failed: ${p.error}`,
		p.logTail
	);
}

/** The message that asks the agent to fix what the preview couldn't take. */
export function fixPushRequest(p: DeployPush): string {
	const what = p.commit ? `Commit ${shortCommit(p.commit.id)}` : 'The last push';
	return withLog(`${what} didn't reach the preview of ${p.app}: ${p.error}`, p.logTail);
}

function withLog(failed: string, logTail: string | null): string {
	const parts = [failed];
	if (logTail) {
		// Longer than any run of backticks in the log.
		const runs = logTail.match(/`+/g) ?? [];
		const fence = '`'.repeat(Math.max(3, ...runs.map((r) => r.length + 1)));
		parts.push(`${fence}\n${logTail.slice(-LOG_CHARS).trim()}\n${fence}`);
	}
	parts.push('Fix the cause and push it to the preview.');
	return parts.join('\n\n');
}

/** One commit being put live, or how that ended. */
export interface DeployPublish {
	id: string;
	app: string;
	commit: DeployCommit;
	liveUrl: string | null;
	state: 'running' | 'stopping' | 'done' | 'failed' | 'cancelled';
	/** What the server is doing, in its own word. */
	step: string | null;
	error: string | null;
	logTail: string | null;
}

/** A push to the preview, or how that ended. */
export interface DeployPush {
	app: string;
	/** `refused`: nothing was pushed. `failed`: the preview couldn't take it. */
	state: 'running' | 'ask' | 'done' | 'waiting' | 'failed' | 'refused';
	/** Known once it was made or found. */
	commit: DeployCommit | null;
	/** Whether the app got a commit it didn't have. */
	fresh: boolean;
	question: string | null;
	error: string | null;
	logTail: string | null;
}

/** A session's app, as the header shows it. */
export class SessionDeploy {
	/** Null: the project deploys nowhere, or that isn't known yet. */
	state = $state.raw<DeployState | null>(null);
	/** The one under way, or the last that failed. */
	publishing = $state<DeployPublish | null>(null);
	/** The push under way, or how the last one ended. */
	pushing = $state<DeployPush | null>(null);
	/** Its dialog is open, so a toast needn't say how it ended. */
	watched = false;
	/** How often it was read, for who waits for the next. */
	reads = $state(0);
	private readonly session: { readonly id: string };
	private reading: Promise<void> | null = null;
	private stale = false;

	constructor(session: { readonly id: string }) {
		this.session = session;
	}

	/** Look again. Calls while one is under way share one more look after it. */
	refresh = (): Promise<void> => {
		if (this.reading) {
			this.stale = true;
			return this.reading;
		}
		this.reading = this.read().finally(() => (this.reading = null));
		return this.reading;
	};

	private async read(): Promise<void> {
		do {
			this.stale = false;
			try {
				this.state = await rpc.deploy_state({ sessionId: this.session.id });
			} catch (e) {
				logDebug('code', "a project's app couldn't be read", { error: errMessage(e) });
			}
		} while (this.stale);
		this.reads += 1;
	}

	get busy(): boolean {
		return this.publishing?.state === 'running' || this.publishing?.state === 'stopping';
	}

	/** Put exactly `commit` live. Goes on when its dialog closes. */
	publish = async (commit: DeployCommit): Promise<void> => {
		const target = this.state?.target;
		if (!target || this.busy) return;
		this.publishing = {
			id: newId('publish'),
			app: target.app,
			commit,
			liveUrl: target.liveUrl,
			state: 'running',
			step: null,
			error: null,
			logTail: null
		};
		// The state's own proxy: writes through it are seen.
		const mine = this.publishing;
		const unlisten = registerCoreEventListener((event) => {
			if (event.type !== 'deployPublishing' || event.id !== mine.id) return;
			mine.step = event.step ?? null;
			// Asked to stop before Rust had it.
			if (mine.state === 'stopping') {
				void rpc.deploy_publish_cancel({ id: mine.id }).catch(() => {});
			}
		});
		try {
			const ended = await rpc.deploy_publish({
				id: mine.id,
				sessionId: this.session.id,
				commit: commit.id
			});
			mine.state = ended.outcome;
			mine.error = ended.error;
			mine.logTail = ended.logTail;
		} catch (e) {
			mine.state = 'failed';
			mine.error = errMessage(e);
		} finally {
			unlisten();
		}
		if (!this.watched) this.tell(mine);
		await this.refresh();
	};

	private tell(p: DeployPublish): void {
		if (p.state === 'failed') {
			showToast(`Couldn't publish ${p.app}: ${p.error}`, { kind: 'error' });
			return;
		}
		this.publishing = null;
		if (p.state === 'done') showToast(`${p.app} is live.`, { kind: 'success' });
		else showToast(`Publishing ${p.app} was cancelled.`);
	}

	/** Stop it. {@link publish} ends once the server has. */
	cancelPublish = async (): Promise<void> => {
		const mine = this.publishing;
		if (mine?.state !== 'running') return;
		mine.state = 'stopping';
		try {
			await rpc.deploy_publish_cancel({ id: mine.id });
		} catch (e) {
			if (mine.state === 'stopping') mine.state = 'running';
			showToast(`Couldn't cancel it: ${errMessage(e)}`, { kind: 'error' });
		}
	};

	/**
	 * Commit `files`, or every change without them, and push to the preview.
	 * With `agreed`, push that commit, which the user was asked about. Goes on
	 * when its dialog closes.
	 */
	push = async (what: { message?: string; files?: string[]; agreed?: string }): Promise<void> => {
		const target = this.state?.target;
		if (!target || this.pushing?.state === 'running') return;
		this.pushing = {
			app: target.app,
			state: 'running',
			commit: null,
			fresh: false,
			question: null,
			error: null,
			logTail: null
		};
		const mine = this.pushing;
		try {
			const ended = await rpc.deploy_push({ sessionId: this.session.id, ...what });
			Object.assign(mine, {
				state: ended.outcome,
				commit: ended.commit,
				fresh: ended.new,
				question: ended.question,
				error: ended.error,
				logTail: ended.logTail
			});
		} catch (e) {
			mine.state = 'refused';
			mine.error = errMessage(e);
		}
		if (!this.watched) this.tellPush(mine);
		await this.refresh();
	};

	private tellPush(p: DeployPush): void {
		// Its dialog, opened again, has the question.
		if (p.state === 'ask') showToast(`Pushing ${p.app} needs your answer.`);
		else if (p.state === 'failed' || p.state === 'refused') {
			showToast(`Couldn't push ${p.app}: ${p.error}`, { kind: 'error' });
		} else {
			this.pushing = null;
			const done = p.state === 'done';
			if (done) showToast(`${p.app}'s preview is up to date.`, { kind: 'success' });
			else showToast(`${p.app} was pushed. Its preview is still updating.`);
		}
	}

	/** Forget how the last push ended. */
	clearPush = (): void => {
		if (this.pushing?.state !== 'running') this.pushing = null;
	};

	/** Forget how the last one ended. */
	clearPublish = (): void => {
		if (!this.busy) this.publishing = null;
	};

	/** New git access for the project; the old token stops working. */
	reconnect = async (): Promise<void> => {
		const { notice } = await rpc.deploy_reconnect({ sessionId: this.session.id });
		showToast(notice ?? 'The project is connected again.', { kind: notice ? 'info' : 'success' });
		await this.refresh();
	};

	/** The project deploys nowhere from now on. Its app stays. */
	disconnect = async (): Promise<void> => {
		const { notice } = await rpc.deploy_target_forget({ sessionId: this.session.id });
		if (notice) showToast(notice);
		this.publishing = null;
		await this.refresh();
	};
}
