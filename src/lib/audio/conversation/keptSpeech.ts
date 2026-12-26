/**
 * What a reply had to say while the conversation was paused, for when it goes
 * on. What is too much to say then stays here for "read the rest". Also what it
 * says while a prompt waits for its answer.
 */

/** How many sentences are said when the conversation goes on. */
const AT_ONCE = 3;

export class KeptSpeech {
	private sentences: string[] = [];
	private failed = false;
	/** What came after the prompt that waits. */
	private later: string[] = [];

	/** The pause cut off `sentences`, or came before them. */
	cut(sentences: string[]): void {
		this.sentences = [...sentences, ...this.sentences];
	}

	/** A sentence came during the pause. After a failure it is a newer turn's. */
	add(sentence: string): void {
		this.failed = false;
		this.sentences.push(sentence);
	}

	/** The turn failed during the pause, which says more than what it said before. */
	fail(): void {
		this.clear();
		this.failed = true;
	}

	clear(): void {
		this.sentences = [];
		this.later = [];
		this.failed = false;
	}

	/** A sentence came while a prompt waits, which goes first. */
	wait(sentence: string): void {
		this.later.push(sentence);
	}

	/** The prompt is gone: what waited for that. */
	release(): string[] {
		return this.later.splice(0);
	}

	/** Whether the turn failed. Asked once: then it has been told. */
	takeFailure(): boolean {
		const failed = this.failed;
		this.failed = false;
		return failed;
	}

	/** The first few sentences, or all of them. The others stay. */
	take(all: boolean): string[] {
		return this.sentences.splice(0, all ? this.sentences.length : AT_ONCE);
	}

	get any(): boolean {
		return this.sentences.length > 0;
	}
}
