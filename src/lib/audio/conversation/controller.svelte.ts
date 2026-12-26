/**
 * A spoken conversation with one chat: what the user says is sent there, and
 * the reply is said aloud while it streams. The engine behind `ConversationIo`
 * hears, and says what it is given; this decides what is sent and what is said.
 */
import { untrack } from 'svelte';
import { SvelteMap } from 'svelte/reactivity';
import {
	conversationAvailable,
	conversationIo,
	type ConversationIo
} from '#lib/audio/conversation/io.ts';
import { SpeechFeed } from '#lib/audio/conversation/speechFeed.ts';
import type { ConversationTarget } from '#lib/audio/conversation/target.ts';
import { turnEvents } from '#lib/audio/conversation/turnEvents.ts';
import {
	claimForConversation,
	getVoiceCaptureStatus,
	isPagePlaying,
	releaseConversation,
	tellNotice
} from '#lib/audio/voiceCapture.svelte.ts';
import type { ConversationEvent } from '#lib/ipc/gen/ConversationEvent.ts';
import { getLiveSettings, getSettings } from '#lib/stores/settings.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import { copyText } from '#lib/utils/copyText.ts';
import { errMessage } from '#lib/utils/error.ts';

/** What a conversation is doing. `held` is apart from it (`Conversation.held`). */
export type ConversationActivity =
	'starting' | 'listening' | 'hearing' | 'working' | 'speaking' | 'off';

const IN_WORDS: Record<ConversationActivity, string> = {
	starting: 'Starting…',
	listening: 'Listening',
	hearing: 'Hearing you',
	working: 'Working',
	speaking: 'Speaking',
	off: 'Off'
};

const NOT_SENT = "I couldn't send that.";
const NOT_HEARD = "I didn't get that. Please say it again.";
const CANT_HEAR = "I can't hear you now. The reason is on screen.";
const ON_SCREEN = 'The answer is on screen.';
/** So many phrases in a row that couldn't be written down turn it off. */
const MOST_FAILED = 3;

/** Something the user is saying, or has said, that hasn't been written down yet. */
interface Phrase {
	speaking: boolean;
	/** Speech was playing, or waiting to, at some time since it began. */
	overSpeech: boolean;
}

export class Conversation {
	private phase = $state<'starting' | 'on' | 'off'>('starting');
	/** A model that it needs is downloading. */
	downloading = $state(false);
	/** Sound that isn't the conversation's plays, so it neither listens nor speaks. */
	held = $state(false);
	/** The speakers echo too much to be talked over. */
	takingTurns = $state(false);

	/** By the engine's `seq`. */
	private readonly phrases = new SvelteMap<number, Phrase>();
	/** What was given to say and hasn't been said, by id. */
	private readonly unsaid = new SvelteMap<number, string>();
	private lastId = 0;

	/** Phrases in a row that couldn't be written down. */
	private failures = 0;
	private lastError: string | null = null;
	/** The sentence after which it turns off. */
	private farewell: number | null = null;

	/** This conversation has sent something: until then no reply is its own. */
	private hasSent = false;
	/** No turn is known to run: the next sign of one is a new turn's. */
	private fresh = true;
	/** The turn that runs, or comes next, was started by speech, so its reply is written for it. */
	private startedAloud = true;
	/** The reply that is spoken; kept after its end, for what it held back. */
	private feed: SpeechFeed | null = null;
	/** What the reply says now came before the user's last words, or was silenced. */
	private dropping = false;
	/** A reply to the user's last words is still to come, or to end. */
	private awaited = false;
	/** The last words given to a running turn, until the model has them. */
	private steering: { accepted: boolean } | null = null;
	/** Part of the awaited reply never came, so where it is gets said once it has ended. */
	private lost = $state(false);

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
		});
	}

	get activity(): ConversationActivity {
		if (this.phase !== 'on') return this.phase;
		const phrases = [...this.phrases.values()];
		if (phrases.some((p) => p.speaking)) return 'hearing';
		if (this.unsaid.size > 0) return 'speaking';
		return this.target.busy() ? 'working' : 'listening';
	}

	/** What it is doing, in words for the user. */
	get state(): string {
		if (this.downloading) return 'Downloading…';
		if (this.held) return 'On hold while audio plays';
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
				this.feed?.push(delta);
			},
			round: () => {
				this.turnBegins();
				this.feed?.roundEnd();
				// Steering that answers a checkpoint is never reported as taken. All
				// that core has when a model call starts is in that call.
				if (this.steering?.accepted) this.steered();
			},
			step: () => {},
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
			showToast(errMessage(e), { kind: 'error' });
			return;
		}
		if (this.phase === 'off') return;
		this.phase = 'on';
		if (isPagePlaying()) this.io.hold(true);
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
		this.dropping = true;
		this.awaited = this.steering !== null;
	}

	/** Sound in the page, which the conversation would hear, starts or stops. */
	hold(on: boolean): void {
		if (this.phase === 'on') this.io.hold(on);
	}

	private onEvent(event: ConversationEvent): void {
		if (this.phase === 'off') return;
		switch (event.type) {
			case 'Started':
				this.phase = 'on';
				return;
			case 'UserSpeaking':
				return this.userSpeaks(event.seq, event.speaking);
			case 'Utterance':
				this.settle(event.seq);
				this.failures = 0;
				if (event.interrupted) this.hush();
				void this.send(event.text, event.interrupted);
				return;
			case 'Dismissed': {
				const overSpeech = this.phrases.get(event.seq)?.overSpeech ?? false;
				this.settle(event.seq);
				if (event.failed) this.notHeard(overSpeech);
				return;
			}
			case 'Spoken':
				return this.ended(event.id);
			case 'Held':
				this.held = event.held;
				return;
			case 'TakingTurns':
				if (this.takingTurns) return;
				this.takingTurns = true;
				showToast('Your speakers echo, so Haruspex listens after it speaks.');
				return;
			case 'Notice':
				return tellNotice(event.message);
			case 'Error':
				this.lastError = event.message;
				showToast(event.message, { kind: 'error' });
				if (event.id !== null) this.ended(event.id);
				return;
			case 'Stopped':
				this.stop();
				if (event.reason === 'Device') {
					showToast('The microphone or speakers were disconnected.', { kind: 'error' });
				}
				return;
		}
	}

	// What the user says.

	private userSpeaks(seq: number, speaking: boolean): void {
		const overSpeech = this.phrases.get(seq)?.overSpeech ?? this.unsaid.size > 0;
		this.phrases.set(seq, { speaking, overSpeech });
	}

	/** The phrase `seq` is written down, or never will be. They end in order. */
	private settle(seq: number): void {
		for (const key of [...this.phrases.keys()]) if (key <= seq) this.phrases.delete(key);
	}

	private notHeard(overSpeech: boolean): void {
		this.failures++;
		if (this.failures === MOST_FAILED) {
			if (this.held) return this.giveUp();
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

	private async send(text: string, interrupted: boolean): Promise<void> {
		const { target } = this;
		const running = target.busy() && !this.fresh;
		const steering = running ? { accepted: false } : null;
		const before = this.dropping;
		if (!target.busy()) {
			this.fresh = true;
			this.startedAloud = true;
		} else if (this.fresh) {
			this.startedAloud = target.spoken();
		}
		// The reply so far is to what was said before: drop it until the model has
		// these words. Before sending, since that can be at once.
		if (running && (interrupted || !this.isOurs())) this.dropping = true;
		this.steering = steering;
		this.hasSent = true;
		this.awaited = true;
		this.lost = false;
		const sent = await target.send(text).catch((e: unknown) => {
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

	private say(text: string): number {
		const id = ++this.lastId;
		if (this.phase !== 'on') return id;
		this.unsaid.set(id, text);
		for (const [seq, phrase] of this.phrases) {
			this.phrases.set(seq, { ...phrase, overSpeech: true });
		}
		this.io.say(id, text);
		return id;
	}

	/** Drop everything that was given to say. */
	private hush(): void {
		this.io.hush();
		for (const id of [...this.unsaid.keys()]) this.ended(id);
	}

	/** A sentence was said, couldn't be, or was dropped. */
	private ended(id: number): void {
		this.unsaid.delete(id);
		if (id === this.farewell) this.giveUp();
	}

	private newFeed(): SpeechFeed {
		const { conversationReadAll, ttsReadTablesByColumn } = getSettings();
		return new SpeechFeed({
			read: conversationReadAll ? 'all' : this.startedAloud ? 'opening' : 'short',
			tablesByColumn: ttsReadTablesByColumn,
			onSentence: (text) => {
				// After the turn's end only `readRest` gives any.
				if (!this.dropping && (this.fresh || this.isOurs())) this.say(text);
			}
		});
	}

	// The target's turns.

	private turnBegins(): void {
		if (!this.fresh) return;
		this.fresh = false;
		this.awaited = this.isOurs();
		if (!this.target.spoken()) this.startedAloud = false;
		this.feed = this.awaited ? this.newFeed() : null;
	}

	/** The model has everything that was sent. */
	private steered(): void {
		this.steering = null;
		if (!this.isOurs() || (this.feed && !this.dropping)) return;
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
		if (cancelled && this.awaited) this.hush();
		this.lost = false;
		this.turnEnds(!cancelled && this.steering !== null);
	}

	private turnEnds(awaited: boolean): void {
		this.fresh = true;
		this.startedAloud = true;
		this.dropping = false;
		this.steering = null;
		this.awaited = awaited;
	}

	/** Events were lost: what is still to come of the reply may lack its start. */
	private missed(): void {
		if (!this.awaited || (this.target.busy() && !this.isOurs())) return;
		this.hush();
		this.feed = null;
		this.awaited = false;
		this.lost = true;
	}

	private sayWhereItIs(): void {
		this.lost = false;
		this.say(ON_SCREEN);
	}
}

// The one conversation of this page.

let current = $state.raw<Conversation | null>(null);

/** The conversation that is on in this page. */
export function getConversation(): Conversation | null {
	return current;
}

/** Whether this page offers conversations: a preview, until every surface has one. */
export function conversationOffered(): boolean {
	return (
		conversationAvailable() && (import.meta.env.DEV || getLiveSettings().voiceConversationPreview)
	);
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
	current = new Conversation(open(), io, () => {
		current = null;
		releaseConversation();
	});
	await current.start();
}

/** Turn it off, if one is on. */
export function stopConversation(): void {
	current?.stop();
}
