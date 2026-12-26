/**
 * A voice engine and a chat for the tests of a spoken conversation, which run
 * them by hand.
 */
import { vi } from 'vitest';
import type { ConversationIo } from '#lib/audio/conversation/io.ts';
import type { ConversationTarget } from '#lib/audio/conversation/target.ts';
import type { ConversationEvent } from '#lib/ipc/gen/ConversationEvent.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';

/** Let everything that is due happen, with a fake clock or the real one. */
export async function settle(): Promise<void> {
	if (vi.isFakeTimers()) await vi.advanceTimersByTimeAsync(0);
	else await new Promise((r) => setTimeout(r));
}

/** The engine, as far as the controller sees it. */
export class FakeIo implements ConversationIo {
	/** Everything that was asked of it, in order. */
	orders: string[] = [];
	said: { id: number; text: string }[] = [];
	emit!: (event: ConversationEvent) => void;
	downloading!: (on: boolean) => void;
	begin!: () => void;
	refuse!: (why: unknown) => void;

	start(onEvent: (e: ConversationEvent) => void, onDownloading: (on: boolean) => void) {
		this.emit = onEvent;
		this.downloading = onDownloading;
		return new Promise<void>((resolve, reject) => {
			this.begin = resolve;
			this.refuse = reject;
		});
	}
	say(id: number, text: string) {
		this.said.push({ id, text });
		this.orders.push(`say ${text}`);
	}
	hush = () => void this.orders.push('hush');
	resume = () => void this.orders.push('resume');
	hold = (on: boolean) => void this.orders.push(`hold ${on}`);
	stop = () => void this.orders.push('stop');

	/** The voice begins `text`, which it was given last, and says it to its end when `whole`. */
	speaks(text: string, whole = true) {
		const id = this.said.findLast((s) => s.text === text)!.id;
		this.emit({ type: 'Speaking', session: 1, id });
		if (whole) this.emit({ type: 'Spoken', session: 1, id });
	}

	/** The voice has said everything it was given. */
	finishSpeaking() {
		for (const { id } of this.said) {
			this.emit({ type: 'Speaking', session: 1, id });
			this.emit({ type: 'Spoken', session: 1, id });
		}
		this.emit({ type: 'SpeechIdle', session: 1 });
	}
}

/** A chat whose turns the test runs by hand. */
export class FakeChat implements ConversationTarget {
	readonly surface = 'chat';
	readonly key = 'c';
	running = $state(false);
	gone = $state(false);
	/** The last message was said aloud. */
	said = false;
	/** One that was opened the turn. */
	opened = false;
	reason: string | null = null;
	sent: string[] = [];
	/** Those of them said over the reply. */
	interrupting: string[] = [];
	accepts = true;
	private turn = 0;
	private round = 0;
	private turnOver: () => void = () => {};
	sessionId = () => 'c';
	label = () => 'Tides';
	busy = () => this.running;
	spoken = () => this.said;
	aloud = () => this.opened;
	blocked = () => this.reason;
	cancel = vi.fn();
	show = vi.fn();
	closed = () => this.gone;

	send = async (text: string, interrupts = false): Promise<boolean> => {
		if (!this.accepts) return false;
		this.sent.push(text);
		if (interrupts) this.interrupting.push(text);
		this.said = true;
		// Steering a turn that runs resolves at once; a new turn, when it has ended.
		if (this.running) return true;
		this.running = this.opened = true;
		await new Promise<void>((r) => (this.turnOver = r));
		return true;
	};

	/** The user types: a new turn, or steering. */
	type() {
		this.said = false;
		if (!this.running) this.opened = false;
		this.running = true;
	}

	/** The session starts a turn itself, when a background command has finished. */
	startsItself(...texts: string[]) {
		this.running = true;
		this.opened = false;
		this.starts(...texts);
	}

	emit(event: object) {
		const ids = { session_id: 'c', turn_id: `t${this.turn}` };
		__emitCoreEventForTest({ ...ids, ...event } as unknown as CoreEvent);
	}
	/** Core starts the turn: its first model call. */
	starts(...texts: string[]) {
		this.turn++;
		this.round = 0;
		this.calls(...texts);
	}
	/** A model call that writes `texts`. */
	calls(...texts: string[]) {
		this.emit({ type: 'toolRoundStart', round: ++this.round });
		this.writes(...texts);
	}
	writes(...texts: string[]) {
		for (const delta of texts) this.emit({ type: 'tokenDelta', delta, provisional: false });
	}
	takesSteering(count = 1) {
		this.emit({ type: 'steeringTaken', count });
	}
	private over() {
		this.running = false;
		this.turnOver();
	}
	/** The event comes first; the window has the turn's end a little later. */
	async ends() {
		this.emit({ type: 'turnComplete', stop_reason: null });
		await settle();
		this.over();
		await settle();
	}
	async fails(cancelled: boolean) {
		this.emit({ type: 'turnError', message: 'no', cancelled });
		await settle();
		this.over();
		await settle();
	}
}
