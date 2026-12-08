/**
 * The text a job run's model turn is writing, as the core streams it. The
 * core runs a job's turns as session `job-<job>-run-<run>` and publishes each
 * turn's tokens like a chat's, so the run view can show them on the running
 * step, as the window's own runner did before the jobs moved to the core.
 */
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';

/** The events a job turn streams that this follows. */
export type JobTurnEvent = Extract<
	CoreEvent,
	{ type: 'tokenDelta' | 'toolRoundStart' | 'turnComplete' | 'turnError' }
>;

const JOB_SESSION = /^job-\d+-run-(\d+)$/;

/** The run a core turn's session belongs to, or null when it isn't a job's. */
export function jobRunOfSession(sessionId: string): number | null {
	const m = JOB_SESSION.exec(sessionId);
	return m ? Number(m[1]) : null;
}

/** Whether `event` is one of a job turn's that `JobTurnText` follows. */
export function isJobTurnEvent(event: CoreEvent): event is JobTurnEvent {
	return (
		(event.type === 'tokenDelta' ||
			event.type === 'toolRoundStart' ||
			event.type === 'turnComplete' ||
			event.type === 'turnError') &&
		jobRunOfSession(event.session_id) !== null
	);
}

interface Followed {
	turnId: string;
	text: string;
	/** The turn ended or started a new model call: its next token starts afresh. */
	fresh: boolean;
	ended: boolean;
}

/**
 * Per run, the text of the turn it is streaming. One turn at a time: a turn
 * that starts while another is still going (a pipeline's parallel turns) is
 * left alone until the first ends, so the step doesn't flicker between them.
 * Each model call starts the text afresh, as the window's runner showed it.
 */
export class JobTurnText {
	private runs = new Map<number, Followed>();

	/** The run and its text to show now, or null when nothing changed. */
	apply(event: JobTurnEvent): { runId: number; text: string } | null {
		const runId = jobRunOfSession(event.session_id);
		if (runId === null) return null;
		const cur = this.runs.get(runId);
		const ours = cur?.turnId === event.turn_id;
		switch (event.type) {
			case 'toolRoundStart':
				if (cur && ours) cur.fresh = true;
				return null;
			case 'turnComplete':
			case 'turnError':
				if (cur && ours) cur.ended = cur.fresh = true;
				return null;
			case 'tokenDelta': {
				if (!event.delta) return null;
				if (cur && !ours && !cur.ended) return null;
				if (!cur || !ours) {
					this.runs.set(runId, {
						turnId: event.turn_id,
						text: event.delta,
						fresh: false,
						ended: false
					});
					return { runId, text: event.delta };
				}
				cur.text = cur.fresh ? event.delta : cur.text + event.delta;
				cur.fresh = false;
				return { runId, text: cur.text };
			}
		}
	}

	/** The text a run is showing, if it streams any. */
	text(runId: number): string | null {
		return this.runs.get(runId)?.text ?? null;
	}

	/**
	 * Drop a run's text: a new progress line replaces it (the pipeline moved
	 * on), and a run that ended has none. A turn still going keeps its place,
	 * so its next token shows again.
	 */
	clear(runId: number): void {
		const cur = this.runs.get(runId);
		if (!cur) return;
		if (cur.ended) {
			this.runs.delete(runId);
			return;
		}
		cur.text = '';
		cur.fresh = true;
	}

	forget(runId: number): void {
		this.runs.delete(runId);
	}
}
