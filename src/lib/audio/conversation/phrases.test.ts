import { describe, expect, it } from 'vitest';
import {
	promptPhrase,
	readPhrase,
	type Meaning,
	type PromptPhrase
} from '#lib/audio/conversation/phrases.ts';

const idle = { paused: false, busy: false, asked: false };
const working = { ...idle, busy: true };
const paused = { ...idle, paused: true };

describe('readPhrase', () => {
	it.each<[string, Meaning]>([
		['Stop.', 'stop'],
		['stop it', 'stop'],
		['Please stop!', 'stop'],
		['Cancel.', 'stop'],
		['Cancel that.', 'stop'],
		['Stop, stop, stop!', 'stop'],
		['Hold on.', 'pause'],
		['Hold on a second…', 'pause'],
		['Pause', 'pause'],
		['Read the rest.', 'readOn'],
		['Read it all.', 'readOn'],
		['Keep reading.', 'readOn'],
		['Start reading again.', 'readOn'],
		['Can you start reading again, please?', 'readOn'],
		['Continue reading.', 'readOn'],
		['Read the whole thing, read the whole thing.', 'readOn']
	])('takes “%s” for a command, idle or not', (text, meaning) => {
		expect(readPhrase(text, idle)).toBe(meaning);
		expect(readPhrase(text, working)).toBe(meaning);
	});

	it.each([
		'Stop the server when the tests finish.',
		'Hold on to that thought.',
		'Cancel that order.',
		"Don't stop.",
		'Read the rest of the file.',
		'Start reading the log.',
		'Read that again.',
		'Okay, do it.',
		'Uh, what time is it?',
		'Uh-uh.',
		'Uh-uh, hmm.',
		'Hmm, no.',
		'Oh, use the other file.',
		'Thank you, that is all.',
		'No, thank you.',
		"I don't know what that means.",
		'Oh no.',
		'Of.',
		'Huh?',
		'No.',
		'',
		'…'
	])('leaves “%s” to the model', (text) => {
		expect(readPhrase(text, idle)).toBeNull();
		expect(readPhrase(text, working)).toBeNull();
	});

	it.each([
		...['Mm.', 'Mhm.', 'Mm-hm.', 'Mm-hmm.', 'Uh-huh.', 'Hmm…', 'Hm', 'Um,', 'Uh.', 'Um, um.'],
		...['Oh.', 'Ooh!', 'Oh, oh.', 'Ah.', 'Aah!', 'Oof.', 'Ugh.', 'Oops.', 'Ha!', 'Ha ha ha.'],
		...['Mm-hmm, hmm,', 'MM', 'Oh, hmm.', 'Uh-huh, mm-hmm.', 'Um, uh…', 'Ah, ha ha.'],
		...['Thank you.', 'Thank you. Thank you.']
	])('passes over “%s” always', (text) => {
		for (const context of [idle, working, paused, { ...working, asked: true }]) {
			expect(readPhrase(text, context)).toBe('ignore');
		}
	});

	it.each(['OK.', 'O.K.', 'Okay.', 'Right.', 'Yeah.', 'Yep!', 'Sure.', 'Got it.', 'I see.'])(
		'passes over “%s” during work, unless it answers a question',
		(text) => {
			expect(readPhrase(text, working)).toBe('ignore');
			expect(readPhrase(text, { ...working, asked: true })).toBeNull();
			expect(readPhrase(text, idle)).toBeNull();
		}
	);

	it.each(["I don't know.", 'I don’t know.', "I don't know. I don't know."])(
		'takes “%s” only for an answer',
		(text) => {
			for (const context of [idle, working]) {
				expect(readPhrase(text, context)).toBe('ignore');
				expect(readPhrase(text, { ...context, asked: true })).toBeNull();
			}
		}
	);

	it.each(["I'm back!", 'I’m back.', 'Im back', 'I am back.', 'Resume.', 'Carry on.'])(
		'ends a pause with “%s”, which is a message otherwise',
		(text) => {
			expect(readPhrase(text, paused)).toBe('resume');
			expect(readPhrase(text, idle)).toBeNull();
			expect(readPhrase(text, working)).toBeNull();
		}
	);

	it.each(['Stop.', 'Hold on.', 'Read the rest.', 'Okay.', "I'm back in the office.", 'Hello?'])(
		'passes over “%s” in a pause',
		(text) => expect(readPhrase(text, paused)).toBe('ignore')
	);
});

describe('promptPhrase', () => {
	it.each<[string, PromptPhrase]>([
		['Approve.', 'yes'],
		['Approved!', 'yes'],
		['Yes, approve.', 'yes'],
		['Yes, do it.', 'yes'],
		['Yes, run it.', 'yes'],
		['Yes. Send it.', 'yes'],
		['Approve, approve.', 'yes'],
		['Always allow.', 'always'],
		['No.', 'no'],
		['No, no, no!', 'no'],
		["No, don't.", 'no'],
		["Don't.", 'no'],
		['Deny.', 'no'],
		['Discard.', 'no'],
		['Uh-uh.', 'no'],
		['Say that again.', 'repeat'],
		['Repeat that.', 'repeat'],
		['Ask again.', 'repeat'],
		['Overwrite.', 'overwrite'],
		['Override it.', 'overwrite'],
		['Keep both.', 'keepBoth'],
		['Cancel.', 'cancel'],
		['Keep going.', 'keepGoing'],
		['Carry on.', 'keepGoing'],
		['Wrap up.', 'wrapUp'],
		['Finish.', 'wrapUp']
	])('takes “%s”', (text, phrase) => {
		expect(promptPhrase(text)).toBe(phrase);
	});

	it.each([
		'I approve of that idea.',
		"Don't approve.",
		'Do not approve.',
		'Not approved.',
		'Approve it later.',
		'Yes.',
		'Yeah.',
		'Okay.',
		'Do it.',
		'Run it.',
		'Approve? No.',
		'Yes, do it tomorrow.',
		'No, use the other one.',
		'Disapprove.',
		'Mm-hm.',
		''
	])('leaves “%s”, which is more or less than an answer', (text) => {
		expect(promptPhrase(text)).toBeNull();
	});
});
