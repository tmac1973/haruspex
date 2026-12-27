/**
 * A voice engine and a chat for the tests of a spoken conversation, which run
 * them by hand.
 */
import { vi } from 'vitest';
import type { CheckpointDecision, CheckpointEvent } from '#lib/agent/turnTypes.ts';
import type { ConversationIo, IoEvent } from '#lib/audio/conversation/io.ts';
import type { ConversationTarget } from '#lib/audio/conversation/target.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';

/** Let everything that is due happen, with a fake clock or the real one. */
export async function settle(): Promise<void> {
	if (vi.isFakeTimers()) await vi.advanceTimersByTimeAsync(0);
	else await new Promise((r) => setTimeout(r));
}

/** How the engine heard some words. */
type Words = { interrupted: boolean; quiet_ms: number; clean: boolean };

/** The engine, as far as the controller sees it. */
export class FakeIo implements ConversationIo {
	/** Everything that was asked of it, in order. */
	orders: string[] = [];
	said: { id: number; text: string }[] = [];
	/** What it hasn't said yet. */
	queue: { id: number; text: string }[] = [];
	/** The user spoke over it, and it waits to be told whether to go on. */
	private waits = false;
	private seq = 1000;
	emit!: (event: IoEvent) => void;
	downloading!: (on: boolean) => void;
	begin!: () => void;
	refuse!: (why: unknown) => void;

	start(onEvent: (e: IoEvent) => void, onDownloading: (on: boolean) => void) {
		this.emit = onEvent;
		this.downloading = onDownloading;
		return new Promise<void>((resolve, reject) => {
			this.begin = resolve;
			this.refuse = reject;
		});
	}
	say(id: number, text: string) {
		this.said.push({ id, text });
		this.queue.push({ id, text });
		this.orders.push(`say ${text}`);
	}
	hush = () => {
		this.queue = [];
		this.waits = false;
		this.orders.push('hush');
	};
	resume = () => {
		this.waits = false;
		this.orders.push('resume');
	};
	hold = (on: boolean) => void this.orders.push(`hold ${on}`);
	stop = () => void this.orders.push('stop');

	/** The voice begins `text`, which it was given last, and says it to its end when `whole`. */
	speaks(text: string, whole = true) {
		const id = this.said.findLast((s) => s.text === text)!.id;
		this.emit({ type: 'Speaking', session: 1, id });
		if (whole) this.emit({ type: 'Spoken', session: 1, id });
	}

	/** The voice says the next `count` sentences to their end, or all that there are. */
	reads(count = Infinity): string[] {
		const read: string[] = [];
		while (this.queue.length > 0 && read.length < count) {
			if (this.waits) throw new Error('the voice waits for resume or hush');
			const { id, text } = this.queue[0];
			this.emit({ type: 'Speaking', session: 1, id });
			if (this.queue.shift()?.id !== id) throw new Error(`“${text}” was dropped as it began`);
			read.push(text);
			this.emit({ type: 'Spoken', session: 1, id });
		}
		return read;
	}

	/** The first sound of the next sentence. */
	starts() {
		this.emit({ type: 'Speaking', session: 1, id: this.queue[0].id });
	}

	/** The user begins to speak. The function it returns ends that, with the words. */
	opens(): (text: string, heard?: Partial<Words>) => Promise<void> {
		const seq = ++this.seq;
		const before = this.queue.length > 0;
		this.emit({ type: 'UserSpeaking', session: 1, seq, speaking: true });
		return async (text, heard = {}) => {
			const interrupted = before || this.queue.length > 0;
			this.waits = heard.interrupted ?? interrupted;
			const words = { interrupted, quiet_ms: interrupted ? 0 : 900, clean: true, ...heard };
			this.emit({ type: 'UserSpeaking', session: 1, seq, speaking: false });
			this.emit({ type: 'Utterance', session: 1, seq, text, ...words });
			await settle();
		};
	}

	/** The user says `text`: over the voice when it speaks, and else after a silence. */
	hears(text: string, heard?: Partial<Words>): Promise<void> {
		return this.opens()(text, heard);
	}

	/** The user makes a sound. The function it returns ends that, and it gave no words. */
	makesSound(): (failed?: boolean) => Promise<void> {
		const seq = ++this.seq;
		this.emit({ type: 'UserSpeaking', session: 1, seq, speaking: true });
		return async (failed = false) => {
			this.emit({ type: 'UserSpeaking', session: 1, seq, speaking: false });
			this.emit({ type: 'Dismissed', session: 1, seq, own: false, failed });
			await settle();
		};
	}

	/** The microphone picks up the voice itself. */
	async hearsItself() {
		const seq = ++this.seq;
		this.emit({ type: 'UserSpeaking', session: 1, seq, speaking: true });
		this.emit({ type: 'UserSpeaking', session: 1, seq, speaking: false });
		this.emit({ type: 'Dismissed', session: 1, seq, own: true, failed: false });
		await settle();
	}

	/** The connection breaks off, and with it goes the engine. */
	async loses(late = false) {
		this.queue = [];
		this.waits = false;
		this.orders = [];
		this.emit({ type: 'Lost', late });
		await settle();
	}

	/** There is another engine. What it is given now is all that it knows. */
	async returns() {
		this.queue = [];
		this.orders = [];
		this.emit({ type: 'Started', session: 1 });
		await settle();
	}

	/** Other sound starts, or ends. */
	async holds(held: boolean) {
		this.emit({ type: 'Held', session: 1, held });
		await settle();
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
	/** The turn waits at a step limit. */
	limit = $state.raw<CheckpointEvent | null>(null);
	/** How that was answered. */
	decided: CheckpointDecision[] = [];
	checkpoint = () => this.limit;
	resolveCheckpoint = (decision: CheckpointDecision) => {
		this.limit = null;
		this.decided.push(decision);
	};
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
	/** The window was cut off from core for a while. */
	missesEvents() {
		__emitCoreEventForTest({ type: 'resyncRequired', last_seq: 9 } as unknown as CoreEvent);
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
