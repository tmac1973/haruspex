import { describe, it, expect } from 'vitest';
import {
	MAX_MALFORMED_TOOL_CALL_RETRIES,
	MAX_MID_ANSWER_LENGTH_CONTINUES,
	MAX_TRUNCATION_RETRIES,
	NUDGE_NOTE,
	NudgeState,
	automaticCheck
} from './nudges';

describe('NudgeState consecutive recovery retry budgets', () => {
	it('allows MAX_MALFORMED_TOOL_CALL_RETRIES consecutive retries and resets on valid progress', () => {
		const n = new NudgeState();
		for (let i = 0; i < MAX_MALFORMED_TOOL_CALL_RETRIES; i++) {
			expect(n.needsMalformedToolCallRetry()).toBe(true);
			n.consumeMalformedToolCallRetry();
		}
		expect(n.needsMalformedToolCallRetry()).toBe(false);
		expect(n.malformedToolCallRetryCount).toBe(MAX_MALFORMED_TOOL_CALL_RETRIES);

		n.resetMalformedToolCallRetries();
		expect(n.needsMalformedToolCallRetry()).toBe(true);
		expect(n.malformedToolCallRetryCount).toBe(0);
	});

	it('allows MAX_MID_ANSWER_LENGTH_CONTINUES consecutive continuations and resets on normal finish', () => {
		const n = new NudgeState();
		for (let i = 0; i < MAX_MID_ANSWER_LENGTH_CONTINUES; i++) {
			expect(n.needsMidAnswerLengthContinue()).toBe(true);
			n.consumeMidAnswerLengthContinue();
		}
		expect(n.needsMidAnswerLengthContinue()).toBe(false);
		expect(n.midAnswerLengthContinueCount).toBe(MAX_MID_ANSWER_LENGTH_CONTINUES);

		n.resetMidAnswerLengthContinues();
		expect(n.needsMidAnswerLengthContinue()).toBe(true);
		expect(n.midAnswerLengthContinueCount).toBe(0);
	});
});

describe('NudgeState truncation retry budget', () => {
	it('allows exactly MAX_TRUNCATION_RETRIES retries, then refuses', () => {
		const n = new NudgeState();
		for (let i = 0; i < MAX_TRUNCATION_RETRIES; i++) {
			expect(n.needsTruncationRetry()).toBe(true);
			n.consumeTruncationRetry();
		}
		// Budget exhausted: the loop must stop asking and fail the turn instead
		// of burning every remaining iteration on the same oversized call.
		expect(n.needsTruncationRetry()).toBe(false);
		expect(n.truncationRetryCount).toBe(MAX_TRUNCATION_RETRIES);
	});

	it('tracks truncation and file-write budgets independently', () => {
		const n = new NudgeState();
		n.consumeTruncationRetry();
		expect(n.fileWriteRetryCount).toBe(0);
		n.consumeFileWriteNudge();
		expect(n.truncationRetryCount).toBe(1);
	});
});

describe('diversity nudge', () => {
	it('fires after a web_search with at most one page opened', () => {
		const n = new NudgeState();
		n.markWebSearchUsed();
		expect(n.needsDiversityNudge(true)).toBe(true);
	});

	// A search for an image model's name, then a drawing: there is nothing to cite (#1317).
	it('does not fire once a picture was drawn', () => {
		const n = new NudgeState();
		n.markWebSearchUsed();
		n.markSomethingMade();
		expect(n.needsDiversityNudge(true)).toBe(false);
	});
});

describe('research nudge', () => {
	it('fires when the only tool used was image_search', () => {
		const n = new NudgeState();
		n.markImageSearchUsed();
		expect(n.needsResearchNudge(true, false)).toBe(true);
	});

	it('does not fire once a web_search has happened', () => {
		const n = new NudgeState();
		n.markImageSearchUsed();
		n.markWebSearchUsed();
		expect(n.needsResearchNudge(true, false)).toBe(false);
	});

	it('does not fire once a page has been fetched', () => {
		const n = new NudgeState();
		n.markImageSearchUsed();
		n.recordFetchedUrl('https://example.com');
		expect(n.needsResearchNudge(true, false)).toBe(false);
	});

	// "Draw me a fox" is not a question about foxes, whatever the model did
	// after drawing it.
	it('does not fire once a picture was drawn', () => {
		const n = new NudgeState();
		n.markSomethingMade();
		n.markImageSearchUsed();
		expect(n.needsResearchNudge(true, false)).toBe(false);
	});

	it('does not fire when no image_search happened', () => {
		const n = new NudgeState();
		expect(n.needsResearchNudge(true, false)).toBe(false);
	});

	// Someone who asked only for a picture has been served. Nudging them into
	// researching a topic they never asked about would be worse than the bug.
	it('does not fire for a request images alone can satisfy', () => {
		const n = new NudgeState();
		n.markImageSearchUsed();
		expect(n.needsResearchNudge(true, true)).toBe(false);
	});

	it('fires at most once per turn', () => {
		const n = new NudgeState();
		n.markImageSearchUsed();
		expect(n.needsResearchNudge(true, false)).toBe(true);
		n.consumeResearchNudge();
		expect(n.needsResearchNudge(true, false)).toBe(false);
	});
});

describe('phantom image nudge', () => {
	it('fires when image markdown was written without any image_search', () => {
		const n = new NudgeState();
		expect(n.needsPhantomImageNudge(true)).toBe(true);
	});

	it('does not fire when the model actually searched', () => {
		const n = new NudgeState();
		n.markImageSearchUsed();
		expect(n.needsPhantomImageNudge(true)).toBe(false);
	});

	it('does not fire when the answer has no image markdown', () => {
		const n = new NudgeState();
		expect(n.needsPhantomImageNudge(false)).toBe(false);
	});

	it('fires at most once per turn', () => {
		const n = new NudgeState();
		expect(n.needsPhantomImageNudge(true)).toBe(true);
		n.consumePhantomImageNudge();
		expect(n.needsPhantomImageNudge(true)).toBe(false);
	});
});

describe('automaticCheck', () => {
	it('marks a nudge as an automatic check the user never sees', () => {
		const text = automaticCheck('STOP. Call image_search.');
		expect(text.startsWith('STOP. Call image_search.')).toBe(true);
		expect(text.endsWith(NUDGE_NOTE)).toBe(true);
		expect(NUDGE_NOTE).toMatch(/not from the user/);
		expect(NUDGE_NOTE).toMatch(/Do not mention/);
	});
});
