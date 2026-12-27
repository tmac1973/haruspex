/**
 * A spoken conversation with one chat: what the user says is sent there, and
 * the reply is said aloud while it streams. The engine behind `ConversationIo`
 * hears, and says what it is given; this decides what is sent and what is said.
 */
import { untrack } from 'svelte';
import { SvelteMap } from 'svelte/reactivity';
import { conversationIo, type ConversationIo, type IoEvent } from '#lib/audio/conversation/io.ts';
import { KeptSpeech } from '#lib/audio/conversation/keptSpeech.ts';
import { readPhrase } from '#lib/audio/conversation/phrases.ts';
import { openAsks, screenNeeded, trustPrompt } from '#lib/audio/conversation/prompts.ts';
import { PromptTalk, type Before } from '#lib/audio/conversation/promptTalk.ts';
import { REST_ON_SCREEN, SpeechFeed } from '#lib/audio/conversation/speechFeed.ts';
import type { ConversationTarget } from '#lib/audio/conversation/target.ts';
import { turnEvents } from '#lib/audio/conversation/turnEvents.ts';
import { WorkingUpdates } from '#lib/audio/conversation/updates.ts';
import {
	claimForConversation,
	getVoiceCaptureStatus,
	isPagePlaying,
	releaseConversation,
	tellNoSound,
	tellNotice
} from '#lib/audio/voiceCapture.svelte.ts';
import type { ConversationEvent } from '#lib/ipc/gen/ConversationEvent.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { getSettings } from '#lib/stores/settings.ts';
import type { CoreToolStepUpdate } from '#lib/stores/chat/coreTurnAwait.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import { copyText } from '#lib/utils/copyText.ts';
import { errMessage } from '#lib/utils/error.ts';

/** What a conversation is doing. `held` is apart from it (`Conversation.held`). */
export type ConversationActivity =
	'starting' | 'listening' | 'hearing' | 'working' | 'speaking' | 'asking' | 'off';

const IN_WORDS: Record<ConversationActivity, string> = {
	starting: 'Starting…',
	listening: 'Listening',
	hearing: 'Hearing you',
	working: 'Working',
	speaking: 'Speaking',
	asking: 'Waiting for your answer',
	off: 'Off'
};

const NOT_SENT = "I couldn't send that.";
const NOT_HEARD = "I didn't get that. Please say it again.";
const CANT_HEAR = "I can't hear you now. The reason is on screen.";
const ON_SCREEN = 'The answer is on screen.';
const STOPPED = 'Stopped.';
const WAITING = "Okay, I'll wait.";
const HERE = "I'm here.";
const FAILED = 'Something went wrong. The details are on screen.';
const RECONNECTED =
	'I lost the connection for a moment. If you said something, please say it again.';
const EMAIL_WAITS = 'The email is waiting in Haruspex on your computer.';
/** A question, also one in quotes. */
const ASKS = /\?["'”’)]*$/;
/** So many phrases in a row that couldn't be written down turn it off. */
const MOST_FAILED = 3;

/** Something the user is saying, or has said, that hasn't been written down yet. */
interface Phrase {
	speaking: boolean;
	/** Speech was playing, or waiting to, at some time since it began. */
	overSpeech: boolean;
	/** What was being asked when it began. */
	before: Before;
}

/** Nothing was asked. */
const NOTHING_ASKED: Before = { talk: null, begun: false, heard: null, at: 0 };
type Utterance = Extract<ConversationEvent, { type: 'Utterance' }>;

/** Something that was given to the voice. */
interface Saying {
	text: string;
	/**
	 * A sentence of a reply, or the conversation's own words. Those in `passing`
	 * are worth nothing later, so a lost connection drops them.
	 */
	kind: 'reply' | 'own' | 'passing';
}

export class Conversation {
	private phase = $state<'starting' | 'on' | 'off'>('starting');
	/** A model that it needs is downloading. */
	downloading = $state(false);
	/** Sound that isn't the conversation's plays, so it neither listens nor speaks. */
	held = $state(false);
	/** "Hold on" was said: nothing is sent or spoken until "I'm back". */
	paused = $state(false);
	/** The speakers echo too much to be talked over. */
	takingTurns = $state(false);
	/** The connection to the engine was lost, and there is no other yet. */
	private offline = $state(false);
	/** Something that the user said may have been lost with it. */
	private lostWords = false;

	/** By the engine's `seq`. */
	private readonly phrases = new SvelteMap<number, Phrase>();
	/** What was given to say and hasn't been said, by id. */
	private readonly unsaid = new SvelteMap<number, Saying>();
	private lastId = 0;
	/** The last sentence that was heard, or began to be, since the user's last words. */
	private lastHeard = '';
	/** What a pause kept from being said. */
	private readonly kept = new KeptSpeech();
	/** What "stop" kept from being said, from the sentence that it cut off, until the next reply. */
	private cutOff: string[] = [];

	/** Phrases in a row that couldn't be written down. */
	private failures = 0;
	private lastError: string | null = null;
	/** The sentence after which it turns off. */
	private farewell: number | null = null;

	/** This conversation has sent something: until then no reply is its own. */
	private hasSent = false;
	/** No turn is known to run: the next sign of one is a new turn's. */
	private fresh = true;
	/** The reply that is spoken; kept after its end, for what it held back. */
	private feed: SpeechFeed | null = null;
	/** What the reply says now came before the user's last words, or was silenced. */
	private dropping = false;
	/** A reply to the user's last words is still to come, or to end. */
	private awaited = false;
	/** The last words given to a running turn, until the model has them. */
	private steering: { accepted: boolean } | null = null;
	/** The model call that runs has written text since the user's last words. */
	private writing = false;
	/** "Stop" was said, and the turn hasn't ended yet. */
	private stopping = $state(false);
	/** A prompt has been read out, or is being read, and waits for its answer. */
	private asking = $state(false);
	/** What was said since, which that turn would only hand back to the input box. */
	private afterStop: string[] = [];
	/** Part of the awaited reply never came, so where it is gets said once it has ended. */
	private lost = $state(false);

	private readonly updates = new WorkingUpdates({
		mayTell: () => this.mayTell(),
		waitsForAnswer: () => this.steering !== null && this.writing,
		needsScreen: () => screenNeeded(this.target),
		tell: (text) => void this.say(text, 'passing')
	});

	/** What the turn asks its user. */
	private readonly prompts = new PromptTalk({
		asks: () => openAsks(this.target),
		trust: () => (['shell', 'code'].includes(this.target.surface) ? trustPrompt() : null),
		starting: () => this.fresh && this.awaited && this.target.busy(),
		say: (text, passing) => this.say(text, passing ? 'passing' : 'own'),
		hush: () => this.hush(),
		free: () => this.phase === 'on' && this.maySpeak(),
		held: () => this.held,
		readsAll: () => getSettings().conversationReadAll,
		// What the reply has said so far often explains what is asked.
		opens: () => this.feed?.roundEnd(),
		asking: (on) => (this.asking = on),
		closes: (spoken) => this.promptCloses(spoken)
	});

	private stopEvents: () => void = () => {};
	private readonly stopEffects: () => void;

	constructor(
		readonly target: ConversationTarget,
		private readonly io: ConversationIo,
		private readonly onOff: () => void = () => {}
	) {
		this.stopEffects = $effect.root(() => {
			$effect(() => {
				if (target.closed()) untrack(() => this.stop());
			});
			$effect(() => {
				if (this.lost && !target.busy()) untrack(() => this.sayWhereItIs());
			});
			$effect(() => {
				if (this.stopping && !target.busy()) untrack(() => this.stopped());
			});
			$effect(() => {
				openAsks(target);
				trustPrompt();
				untrack(() => {
					this.lookAtPrompts();
					this.prompts.next();
				});
			});
		});
	}

	get activity(): ConversationActivity {
		if (this.phase !== 'on') return this.phase;
		if (this.offline) return 'starting';
		const phrases = [...this.phrases.values()];
		if (phrases.some((p) => p.speaking)) return 'hearing';
		if (this.unsaid.size > 0) return 'speaking';
		if (this.asking) return 'asking';
		return this.target.busy() ? 'working' : 'listening';
	}

	/** What it is doing, in words for the user. */
	get state(): string {
		if (this.downloading) return 'Downloading…';
		if (this.offline) return 'Reconnecting…';
		if (this.held) return 'On hold while audio plays';
		if (this.paused) return "Paused. Say “I'm back”.";
		return IN_WORDS[this.activity];
	}

	/** Something the user said is being written down. */
	get transcribing(): boolean {
		return this.phase === 'on' && [...this.phrases.values()].some((p) => !p.speaking);
	}

	async start(): Promise<void> {
		this.stopEvents = turnEvents(() => this.target.sessionId(), {
			text: (delta) => {
				this.turnBegins();
				this.writing = true;
				this.feed?.push(delta);
			},
			round: () => {
				this.turnBegins();
				this.writing = false;
				this.updates.round();
				this.feed?.roundEnd();
				// Steering that answers a checkpoint is never reported as taken. All
				// that core has when a model call starts is in that call.
				if (this.steering?.accepted) this.steered();
			},
			step: (step) => {
				this.updates.step(step);
				this.tellOfEmail(step);
			},
			steered: () => {
				this.turnBegins();
				this.steered();
			},
			missed: () => this.missed(),
			done: () => this.done(),
			failed: ({ cancelled }) => this.failed(cancelled)
		});
		try {
			await this.io.start(
				(event) => this.onEvent(event),
				(downloading) => (this.downloading = downloading)
			);
		} catch (e) {
			// It was turned off meanwhile: that isn't a failure.
			if (this.phase === 'off') return;
			this.stop();
			tellEnd(errMessage(e));
			return;
		}
		if (this.phase === 'off') return;
		this.phase = 'on';
		if (isPagePlaying()) this.io.hold(true);
		this.prompts.next();
	}

	/** Turn it off. A turn that runs goes on, and its reply is on screen. */
	stop(): void {
		if (this.phase === 'off') return;
		this.phase = 'off';
		this.downloading = false;
		this.phrases.clear();
		this.unsaid.clear();
		this.feed = null;
		this.lost = false;
		this.updates.over();
		this.stopEvents();
		this.stopEffects();
		this.io.stop();
		this.onOff();
	}

	/** A click means `silence`, since talking over it isn't possible: anything else turns it off. */
	get clickSilences(): boolean {
		return this.takingTurns && this.activity === 'speaking';
	}

	/** Stop speaking, and say no more of this reply. */
	silence(): void {
		this.hush();
		// The reply goes on after the answer.
		if (this.asking) return this.prompts.silenced();
		this.kept.clear();
		// Its turn has ended: what comes next is another reply.
		if (!this.fresh) {
			this.dropping = true;
			this.awaited = this.steering !== null;
			if (!this.awaited) this.updates.over();
		}
		this.prompts.next();
	}

	/** Sound in the page, which the conversation would hear, starts or stops. */
	hold(on: boolean): void {
		if (this.phase === 'on') this.io.hold(on);
	}

	private onEvent(event: IoEvent): void {
		if (this.phase === 'off') return;
		this.handle(event);
		this.lookAtPrompts();
		this.prompts.next();
	}

	/** Take up what the turn asks now. One that is being stopped asks nothing more. */
	private lookAtPrompts(): void {
		if (this.stopping) this.prompts.turnOver();
		else this.prompts.refresh();
	}

	private handle(event: IoEvent): void {
		switch (event.type) {
			case 'Started':
				this.phase = 'on';
				if (this.offline) this.goesOnline();
				return;
			case 'Lost':
				return this.goesOffline(event.late);
			case 'Ended':
				this.stop();
				return tellEnd(event.why);
			case 'UserSpeaking':
				return this.userSpeaks(event.seq, event.speaking);
			case 'Utterance': {
				const before = this.phrases.get(event.seq)?.before ?? NOTHING_ASKED;
				// Words come in the order that they were said.
				for (const seq of [...this.phrases.keys()]) if (seq <= event.seq) this.phrases.delete(seq);
				this.failures = 0;
				return this.heard(event, before);
			}
			case 'Dismissed': {
				const { overSpeech = false, before = NOTHING_ASKED } = this.phrases.get(event.seq) ?? {};
				// Words said before it may still be on their way.
				this.phrases.delete(event.seq);
				if (event.failed) this.notHeard(overSpeech);
				this.prompts.dismissed(event.own, before);
				return;
			}
			case 'Speaking':
				return this.begins(event.id);
			case 'Spoken':
				this.prompts.spoken(event.id);
				return this.ended(event.id);
			case 'Held':
				this.held = event.held;
				if (!event.held) this.prompts.again();
				return;
			case 'TakingTurns':
				if (this.takingTurns) return;
				this.takingTurns = true;
				showToast('Your speakers echo, so Haruspex listens after it speaks.');
				return;
			case 'Notice':
				return tellNotice(event.message);
			case 'NoSound':
				// Nobody is to be heard now, so it may well be muted.
				if (!this.paused) tellNoSound();
				return;
			case 'Error':
				this.lastError = event.message;
				showToast(event.message, { kind: 'error' });
				if (event.id !== null) {
					this.prompts.failed(event.id);
					this.ended(event.id);
				}
				return;
			case 'Stopped':
				this.stop();
				if (event.reason === 'Device') {
					showToast('The microphone or speakers were disconnected.', { kind: 'error' });
				} else if (event.reason === 'Speech') {
					showToast("Haruspex can't speak now. The answer is on screen.", { kind: 'error' });
				}
				return;
		}
	}

	/** The engine is gone, and with it what it was hearing. */
	private goesOffline(late: boolean): void {
		this.offline = true;
		this.lostWords ||= late || this.phrases.size > 0;
		this.phrases.clear();
		this.held = false;
	}

	/** Another engine listens, which has yet to say what the one before didn't. */
	private goesOnline(): void {
		this.offline = false;
		if (isPagePlaying()) this.io.hold(true);
		this.prompts.afresh();
		const left = [...this.unsaid];
		const told = left.some(([, { text }]) => text === RECONNECTED);
		if (this.lostWords && !told) this.say(RECONNECTED);
		this.lostWords = false;
		for (const [id, { text, kind }] of left) {
			if (kind === 'passing' || this.paused) this.ended(id);
			else this.io.say(id, text);
		}
	}

	// What the user says.

	private userSpeaks(seq: number, speaking: boolean): void {
		const { overSpeech = this.unsaid.size > 0, before = this.prompts.now() } =
			this.phrases.get(seq) ?? {};
		this.phrases.set(seq, { speaking, overSpeech, before });
	}

	private notHeard(overSpeech: boolean): void {
		this.failures++;
		if (this.failures === MOST_FAILED) {
			if (this.held || this.paused) return this.giveUp();
			this.farewell = this.say(CANT_HEAR);
		} else if (!overSpeech && this.farewell === null) {
			// Speech that carries on already shows that it wasn't heard.
			this.say(NOT_HEARD);
		}
	}

	/** Turn off, with the reason on screen once more: its toast may be gone by now. */
	private giveUp(): void {
		this.stop();
		if (this.lastError) showToast(this.lastError, { kind: 'error' });
	}

	/**
	 * An answer to a prompt, a command, something to pass over, or a message.
	 * Speech that was `interrupted` waits until it is told what to do.
	 */
	private heard(words: Utterance, before: Before): void {
		if (!this.paused && this.answers(words, before)) return;
		const { text, interrupted } = words;
		const meaning = readPhrase(text, {
			paused: this.paused,
			busy: interrupted || this.target.busy(),
			asked: ASKS.test(this.lastHeard)
		});
		switch (meaning) {
			case 'ignore':
				if (interrupted && this.paused) this.hush();
				else if (interrupted) this.io.resume();
				return;
			case 'stop':
				return this.stopTurn();
			case 'pause':
				return this.pause();
			case 'resume':
				return this.goOn();
			case 'readOn':
				if (this.readOn(interrupted)) return;
		}
		if (interrupted) this.hush();
		void this.send(text, interrupted);
	}

	/** Words said while the turn asks something. False when they are about anything else. */
	private answers({ text, interrupted, quiet_ms, clean }: Utterance, before: Before): boolean {
		this.lookAtPrompts();
		// Only what began after these words is left.
		const goesOn = this.phrases.size > 0;
		switch (this.prompts.hears({ text, interrupted, quietMs: quiet_ms, clean, goesOn }, before)) {
			case 'message':
				return false;
			case 'pass':
				if (interrupted) this.io.resume();
				return true;
			case 'stop':
				this.stopTurn();
				return true;
			case 'pause':
				this.pause();
				return true;
			case 'done':
				return true;
		}
	}

	/** "Stop": no more of this reply, and the end of the turn that runs. */
	private stopTurn(): void {
		// Until a turn's first sign, the reply here is the one before it.
		const begun = !(this.fresh && this.target.busy());
		const rest = begun && this.speaks() ? this.takeRest() : [];
		if (rest.length > 0 || !begun) this.cutOff = rest;
		this.hush();
		this.feed = null;
		this.kept.clear();
		this.prompts.stopped();
		this.steering = null;
		this.awaited = false;
		this.lost = false;
		this.afterStop = [];
		this.updates.over();
		if (!this.target.busy()) return;
		this.dropping = true;
		this.stopping = true;
		this.target.cancel();
		this.say(STOPPED);
	}

	/** All that the reply still had to say. */
	private takeRest(): string[] {
		const unsaid = [...this.unsaid.values()].filter((s) => s.kind === 'reply').map((s) => s.text);
		const kept = [...this.kept.take(true), ...this.kept.release()];
		const rest = [...unsaid, ...kept, ...(this.feed?.takeRest() ?? [])];
		return rest.filter((text) => text !== REST_ON_SCREEN);
	}

	/** The turn that "stop" was for has ended. */
	private stopped(): void {
		this.stopping = false;
		const words = this.afterStop.splice(0).join('\n\n');
		if (words) void this.send(words, false);
	}

	/** "Hold on": a turn that runs goes on, and what it says is kept. */
	private pause(): void {
		const unsaid = [...this.unsaid.values()];
		this.kept.cut(unsaid.filter((s) => s.kind === 'reply').map((s) => s.text));
		if (unsaid.some((s) => s.text === FAILED)) this.kept.fail();
		this.hush();
		this.say(WAITING);
		this.paused = true;
	}

	/** "I'm back". */
	private goOn(): void {
		this.paused = false;
		this.hush();
		this.prompts.again();
		this.say(HERE);
		if (this.kept.takeFailure()) return void this.say(FAILED);
		if (!this.speaks()) return this.kept.clear();
		for (const text of this.kept.take(getSettings().conversationReadAll)) this.sayNow(text);
		if (this.kept.any) this.say(REST_ON_SCREEN);
	}

	/** "Read the rest", also after "stop". False when there is nothing more to say. */
	private readOn(interrupted: boolean): boolean {
		const more = this.speaks() && (this.kept.any || this.feed?.holdsBack);
		const speaking = interrupted && [...this.unsaid.values()].some((s) => s.kind === 'reply');
		if (!more && !speaking && this.cutOff.length === 0) return false;
		if (interrupted) this.io.resume();
		for (const text of this.cutOff.splice(0)) this.sayNow(text);
		if (!more) return true;
		for (const text of this.kept.take(true)) {
			if (text !== REST_ON_SCREEN) this.sayNow(text);
		}
		this.feed?.readRest();
		return true;
	}

	private async send(text: string, interrupted: boolean): Promise<void> {
		if (this.stopping) {
			this.afterStop.push(text);
			return;
		}
		const { target } = this;
		const running = target.busy() && !this.fresh;
		const steering = running ? { accepted: false } : null;
		const before = this.dropping;
		if (!target.busy()) {
			this.fresh = true;
			this.dropping = false;
		}
		// The reply so far is to what was said before: drop it until the model has
		// these words. Before sending, since that can be at once.
		if (running && (interrupted || !this.isOurs())) this.dropping = true;
		this.steering = steering;
		this.hasSent = true;
		this.awaited = true;
		this.lost = false;
		this.writing = false;
		this.lastHeard = '';
		this.updates.asked();
		const sent = await target.send(text, interrupted).catch((e: unknown) => {
			console.warn('conversation: the words were not sent:', errMessage(e));
			return false;
		});
		if (sent) {
			if (steering) steering.accepted = true;
			return;
		}
		this.steering = null;
		this.dropping = before;
		this.awaited = running;
		if (!running) this.updates.over();
		// The words were to answer a pause, which still waits.
		this.prompts.again();
		this.say(NOT_SENT);
		showToast(`Not sent: ${text}`, {
			kind: 'error',
			actionLabel: 'Copy',
			onAction: () => void copyText(text).catch(() => showToast("Couldn't copy the text."))
		});
	}

	/** The last message came from this conversation, so the reply that runs is spoken. */
	private isOurs(): boolean {
		return this.hasSent && this.target.spoken();
	}

	// What Haruspex says.

	private say(text: string, kind: Saying['kind'] = 'own'): number {
		const id = ++this.lastId;
		if (this.phase !== 'on' || this.paused) return id;
		this.unsaid.set(id, { text, kind });
		for (const [seq, phrase] of this.phrases) {
			this.phrases.set(seq, { ...phrase, overSpeech: true });
		}
		this.io.say(id, text);
		return id;
	}

	/** Say a sentence of the reply, or keep it until a prompt is answered or a pause ends. */
	private sayReply(text: string): void {
		if (this.prompts.waiting) return this.kept.wait(text);
		if (this.paused) return this.kept.add(text);
		this.sayNow(text);
	}

	private sayNow(text: string): void {
		this.updates.answered();
		this.say(text, 'reply');
	}

	/** What the reply says now is for the user's ears. */
	private speaks(): boolean {
		// After the turn's end only what was kept back is still to come.
		return !this.dropping && (this.fresh || this.isOurs());
	}

	/** Neither of the two speaks. */
	private quiet(): boolean {
		return this.unsaid.size === 0 && this.phrases.size === 0;
	}

	/** Nothing is in the way of something new to say. */
	private maySpeak(): boolean {
		return this.quiet() && !this.held && !this.paused && !this.offline;
	}

	/** Now is the time for a remark or an update, if one is due. */
	private mayTell(): boolean {
		if (!this.maySpeak() || this.prompts.waiting) return false;
		return this.awaited && this.isOurs() && this.target.busy();
	}

	/** An email to look over opens in the window, which a browser's user may not see. */
	private tellOfEmail({ toolName, status }: CoreToolStepUpdate): void {
		if (isTauriRuntime() || toolName !== 'email_compose' || status !== 'running') return;
		if (this.awaited && this.speaks()) this.sayReply(EMAIL_WAITS);
	}

	/** A prompt is answered or gone, so the reply goes on. */
	private promptCloses(spoken: boolean): void {
		this.lastHeard = '';
		if (spoken && this.awaited) this.updates.asked();
		const later = this.kept.release();
		if (this.speaks()) for (const text of later) this.sayReply(text);
	}

	/** Drop everything that was given to say. */
	private hush(): void {
		this.io.hush();
		this.prompts.hushed();
		for (const id of [...this.unsaid.keys()]) this.ended(id);
	}

	/** A sentence is heard. */
	private begins(id: number): void {
		this.lastHeard = this.unsaid.get(id)?.text ?? '';
		this.prompts.begins(id);
	}

	/** A sentence was said, couldn't be, or was dropped. */
	private ended(id: number): void {
		if (this.unsaid.delete(id) && this.unsaid.size === 0) this.updates.quiet();
		if (id === this.farewell) this.giveUp();
	}

	private newFeed(): SpeechFeed {
		const { conversationReadAll, ttsReadTablesByColumn } = getSettings();
		return new SpeechFeed({
			read: conversationReadAll ? 'all' : this.target.aloud() ? 'opening' : 'short',
			tablesByColumn: ttsReadTablesByColumn,
			onSentence: (text) => {
				if (this.speaks()) this.sayReply(text);
			}
		});
	}

	// The target's turns.

	private turnBegins(): void {
		if (!this.fresh) return;
		this.fresh = false;
		this.cutOff = [];
		// "Stop" can come before the first sign of the turn that it is for.
		this.awaited = this.isOurs() && !this.dropping;
		this.feed = this.awaited ? this.newFeed() : null;
		if (!this.paused || !this.awaited) this.kept.clear();
		if (this.awaited) this.updates.began();
	}

	/** The model has everything that was sent. */
	private steered(): void {
		this.steering = null;
		if (!this.isOurs()) return this.kept.clear();
		if (this.feed && !this.dropping) return;
		this.kept.clear();
		this.updates.began();
		this.dropping = false;
		this.awaited = true;
		this.lost = false;
		this.feed = this.newFeed();
	}

	private done(): void {
		if (this.fresh) return;
		if (!this.dropping && this.isOurs()) this.feed?.finish();
		// Words that came too late for this turn are the next message.
		this.turnEnds(this.steering !== null);
	}

	private failed(cancelled: boolean): void {
		// The late end of a turn that was stopped before the last message.
		if (this.fresh && cancelled) return;
		this.prompts.turnOver();
		const told = !cancelled && (this.awaited || this.lost) && this.isOurs();
		if (cancelled && this.awaited) {
			this.hush();
			this.kept.clear();
		}
		this.lost = false;
		this.turnEnds(!cancelled && this.steering !== null);
		if (told && this.paused) this.kept.fail();
		else if (told) this.say(FAILED);
	}

	private turnEnds(awaited: boolean): void {
		this.fresh = true;
		this.dropping = false;
		this.steering = null;
		this.awaited = awaited;
		if (awaited) this.updates.round();
		else this.updates.over();
	}

	/** Events were lost: what is still to come of the reply may lack its start. */
	private missed(): void {
		if (!this.awaited || (this.target.busy() && !this.isOurs())) return;
		// A read-back is whole: only what waits behind it may lack its start.
		if (!this.asking) this.hush();
		this.feed = null;
		this.kept.clear();
		this.awaited = false;
		this.updates.over();
		this.lost = true;
		this.prompts.next();
	}

	private sayWhereItIs(): void {
		this.lost = false;
		this.sayReply(ON_SCREEN);
	}
}

/** Say why it ended, once the page is seen: a toast is gone after some seconds. */
function tellEnd(why: string): void {
	if (!document.hidden) return showToast(why, { kind: 'error' });
	document.addEventListener('visibilitychange', () => tellEnd(why), { once: true });
}

// The one conversation of this page.

let current = $state.raw<Conversation | null>(null);

/** The conversation that is on in this page. */
export function getConversation(): Conversation | null {
	return current;
}

/** Start one with the target that `open` gives, unless the microphone is in use here. */
export async function startConversation(open: () => ConversationTarget): Promise<void> {
	const io = conversationIo();
	if (!io) return;
	if (!claimForConversation((on) => current?.hold(on))) {
		if (['listening', 'paused'].includes(getVoiceCaptureStatus())) {
			showToast('Turn off constant listening first.');
		}
		return;
	}
	const target = open();
	const blocked = target.blocked();
	if (blocked) {
		releaseConversation();
		showToast(blocked, { kind: 'error' });
		return;
	}
	current = new Conversation(target, io, () => {
		current = null;
		releaseConversation();
	});
	await current.start();
}

/** Turn it off, if one is on. */
export function stopConversation(): void {
	current?.stop();
}
