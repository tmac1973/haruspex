/** What a turn asks its user, read out and answered by voice. */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { FakeChat, FakeIo, settle } from '#lib/audio/conversation/conversationFakes.svelte.ts';

const h = vi.hoisted(() => ({
	settings: { conversationReadAll: false, ttsReadTablesByColumn: true },
	toasts: [] as string[]
}));

vi.mock('#lib/stores/settings.ts', () => ({
	getSettings: () => h.settings,
	getLiveSettings: () => h.settings,
	isUnattended: () => false
}));
vi.mock('#lib/stores/toasts.svelte.ts', () => ({
	showToast: (message: string) => h.toasts.push(message)
}));

import { Conversation } from '#lib/audio/conversation/controller.svelte.ts';
import { askCameraUse } from '#lib/stores/cameraApproval.svelte.ts';
import {
	askCommandApproval,
	getPendingCommandApproval,
	resolveCommandApproval
} from '#lib/stores/codeCommandApproval.svelte.ts';
import {
	askEmailReview,
	getPendingEmailReview,
	resolveEmailReview,
	showsEmailReview,
	type EmailDraft
} from '#lib/stores/emailReview.svelte.ts';
import { askFileConflict } from '#lib/stores/fileConflict.svelte.ts';
import { askMcpApproval } from '#lib/stores/mcpApproval.svelte.ts';
import { askMemoryApproval } from '#lib/stores/memoryApproval.svelte.ts';
import { askRepoTrust } from '#lib/stores/repoTrust.svelte.ts';
import { askApproval } from '#lib/stores/sandboxApproval.svelte.ts';
import { askScreenCapture } from '#lib/stores/screenCaptureApproval.svelte.ts';
import { askSkillApproval, noteSkillEdited } from '#lib/stores/skillApproval.svelte.ts';
import { askUserQuestion, type UserQuestionRequest } from '#lib/stores/userQuestion.svelte.ts';

const FIRST = 'When I finish, say approve to go ahead.';
const TESTS = [FIRST, 'It wants to run: npm test.', 'Shall I?'];
const ONCE_MORE = 'Say that once more.';
const FOUR = 'Rain is due. Friday looks dry. Saturday is wet. I will write it down. ';

let io: FakeIo;
let chat: FakeChat;
let conversation: Conversation;
/** Withdraws what the turn asks. */
let turn: AbortController;
/** What the user's answers did, in order. */
let answers: unknown[];

const wait = (seconds: number) => vi.advanceTimersByTimeAsync(seconds * 1000);
/** Keep what `answer` comes to. A question that is withdrawn has none. */
const answered = (answer: Promise<unknown>) =>
	void answer.then(
		(a) => answers.push(a),
		() => {}
	);

/** The turn of `sessionId` asks whether it may run `command`. */
async function asks(command = 'npm test', sessionId = 'c') {
	const { signal } = turn;
	answered(askCommandApproval({ command, reasons: [], sessionId, signal }));
	await settle();
}

async function question(over: Partial<UserQuestionRequest> = {}) {
	const options = [{ label: 'Postgres' }, { label: 'SQLite' }];
	const q = { question: 'Which database do you want?', options, chatId: 'c', ...over };
	answered(askUserQuestion(q, turn.signal));
	await settle();
}

/** A turn runs, and has said `texts`. */
async function works(...texts: string[]) {
	await io.hears('plan my week');
	chat.starts(...texts);
	await settle();
}

beforeEach(async () => {
	vi.useFakeTimers();
	h.toasts = [];
	h.settings.conversationReadAll = false;
	answers = [];
	turn = new AbortController();
	io = new FakeIo();
	chat = new FakeChat();
	conversation = new Conversation(chat, io);
	void conversation.start();
	io.begin();
	await settle();
	return async () => {
		conversation.stop();
		turn.abort();
		while (getPendingEmailReview()) resolveEmailReview({ kind: 'discarded', note: '' });
		await settle();
		expect(vi.getTimerCount()).toBe(0);
		vi.useRealTimers();
	};
});

const DRAFT: EmailDraft = {
	accountId: 'a',
	to: ['Sam Lee <sam@example.com>'],
	cc: ['ops@example.com'],
	subject: 'Friday',
	body: 'Hi Sam,\nsee https://example.com/a-b.',
	attachments: [{ name: 'plan.pdf', partId: 'p1', size: 3 }]
} as unknown as EmailDraft;

/** The dialog shows the draft, as the modal does. */
function showsDraft(over: Partial<Parameters<typeof showsEmailReview>[0]> = {}) {
	return showsEmailReview({
		edited: () => false,
		send: async () => {
			resolveEmailReview({ kind: 'sent', messageId: 'm', to: [] });
			return true;
		},
		discard: () => resolveEmailReview({ kind: 'discarded', note: '' }),
		...over
	});
}

const save = vi.fn(async () => {});

/** One of each approval: what opens it, what each answer gives, and what is read out. */
const APPROVALS: Record<
	string,
	{ ask: () => Promise<unknown>; yes: unknown; no: unknown; short: string[]; all: string[] }
> = {
	command: {
		ask: () =>
			askCommandApproval({
				command: 'rm -rf build | tee log',
				reasons: [
					{ id: 'rm', label: 'deletes files' },
					{ id: 'x', label: 'writes a log' }
				] as never,
				sessionId: 'c',
				signal: turn.signal
			}),
		yes: 'allow_once',
		no: 'deny',
		short: [
			'It wants to run: rm dash rf build pipe tee log.',
			"It's flagged: deletes files.",
			'Shall I?'
		],
		all: [
			'It wants to run:',
			'rm dash rf build pipe tee log',
			"It's flagged: deletes files and writes a log.",
			'Shall I?'
		]
	},
	sandbox: {
		ask: () =>
			askApproval(
				{ code: 'import os\n\nprint(os.name)', mode: 'chat' as never, chatId: 'c' },
				turn.signal
			),
		yes: 'allow_once',
		no: 'deny',
		short: ['It wants to run some Python.', 'The code is on screen.', 'Shall I?'],
		all: [
			'It wants to run this Python.',
			'import os',
			'print open bracket os dot name close bracket',
			'Shall I?'
		]
	},
	'a tool': {
		ask: () =>
			askMcpApproval(
				{
					serverId: 's',
					serverLabel: 'GitHub',
					toolName: 'create_issue',
					description: 'Opens an issue.',
					annotations: { destructiveHint: true } as never,
					args: { title: 'It breaks', url: 'https://example.com', labels: ['bug', 'ui'], at: null },
					sessionId: 'c'
				},
				turn.signal
			),
		yes: 'allow_once',
		no: 'deny',
		short: ['It wants to use create issue from GitHub.', 'The details are on screen.', 'Shall I?'],
		all: [
			'It wants to use create issue from GitHub.',
			'Opens an issue.',
			'This tool may delete or overwrite things.',
			'title: It breaks.',
			'url: https colon slash slash example dot com.',
			'labels: bug and ui.',
			'at: nothing.',
			'Shall I?'
		]
	},
	'a memory': {
		ask: () =>
			askMemoryApproval(
				{ content: 'Tea at four.', category: 'preference' as never, chatId: 'c' },
				turn.signal
			),
		yes: 'allow_once',
		no: 'deny',
		short: ['It wants to remember: Tea at four.', 'Shall I?'],
		all: ['It wants to remember, as a preference:', 'Tea at four.', 'Shall I?']
	},
	'a skill': {
		ask: () =>
			askSkillApproval(
				{
					kind: 'skill',
					update: false,
					name: 'release-notes',
					dir: '/s',
					project: false,
					text: '# Notes\n\n- Run `git log`.',
					current: null,
					save,
					sessionId: 'c'
				},
				turn.signal
			),
		yes: { kind: 'saved', edited: false },
		no: { kind: 'rejected', reason: '' },
		short: ['It wants to save the skill release notes.', 'The text is on screen.', 'Shall I?'],
		all: [
			'It wants to save the skill release notes.',
			'It goes in your skills.',
			'Notes',
			'Run git log.',
			'Shall I?'
		]
	},
	'the screen': {
		ask: () => askScreenCapture({ target: 'screen', chatId: 'c', sessionId: null }, turn.signal),
		yes: 'allow',
		no: 'deny',
		short: ['It wants to look at your screen.', 'Shall I?'],
		all: ['It wants to look at your screen.', 'Shall I?']
	},
	'a camera': {
		ask: () => askCameraUse({ cameras: ['Porch'], action: 'look', chatId: 'c' }, turn.signal),
		yes: 'allow',
		no: 'deny',
		short: ['It wants to look through the Porch camera.', 'Shall I?'],
		all: ['It wants to look through the Porch camera.', 'Shall I?']
	},
	'an email': {
		ask: () => {
			const sent = askEmailReview(DRAFT, [], { sessionId: 'c' });
			const gone = showsDraft();
			return sent.finally(gone);
		},
		yes: { kind: 'sent', messageId: 'm', to: [] },
		no: { kind: 'discarded', note: '' },
		short: [
			'It wants to send an email to Sam Lee, at sam at example dot com and ops at example dot com.',
			'Subject: Friday.',
			'It has plan dot pdf attached.',
			'The text is on screen.',
			'Shall I?'
		],
		all: [
			'It wants to send an email to Sam Lee, at sam at example dot com.',
			'With a copy to ops at example dot com.',
			'Subject: Friday.',
			'Hi Sam,',
			'see https colon slash slash example dot com slash a dash b.',
			'It has plan dot pdf attached.',
			'Shall I?'
		]
	}
};

describe.each(Object.entries(APPROVALS))('approving %s', (_, { ask, yes, no, short, all }) => {
	beforeEach(async () => {
		await works();
		answered(ask());
		await settle();
	});

	it('runs it once, after the whole read-back and an "approve"', async () => {
		expect(io.reads()).toEqual([FIRST, ...short]);
		await io.hears('Approve.');
		expect(answers).toEqual([yes]);
		await io.hears('Approve.');
		expect(answers).toHaveLength(1);
	});

	it('is refused by a no, also over the read-back', async () => {
		io.reads(1);
		await io.hears('No.');
		expect(answers).toEqual([no]);
		expect(io.queue).toEqual([]);
		expect(chat.sent).toHaveLength(1);
	});

	it('runs nothing for words that only sound like a yes', async () => {
		io.reads();
		for (const text of ['I approve of that idea.', 'Yes.', 'Okay.']) {
			await io.hears(text);
			expect(answers).toEqual([]);
			io.reads();
		}
	});

	it('reads all of it with whole replies, and runs nothing before the end of that', async () => {
		h.settings.conversationReadAll = true;
		// It had only been given to the voice.
		await io.hears('Say that again.');
		const whole = [FIRST, ...all];
		for (let heard = 1; heard < whole.length; heard++) {
			io.reads(heard);
			await io.hears('Approve.');
			expect(answers).toEqual([]);
		}
		expect(io.reads()).toEqual(whole);
		await io.hears('What does that do?');
		const again = io.reads();
		expect(again[0]).toBe(FIRST);
		expect(again.filter((s) => s.includes('on screen'))).toEqual([]);
		expect(again.length).toBeLessThanOrEqual(whole.length);
		await io.hears('Say that again.');
		expect(io.reads()).toEqual(whole);
		await io.hears('Approve.');
		expect(answers).toEqual([yes]);
	});
});

describe('an "approve" that runs nothing', () => {
	beforeEach(async () => {
		await works();
		await asks();
	});
	const nothingRan = () => {
		expect(answers).toEqual([]);
		expect(getPendingCommandApproval()?.command).toBe('npm test');
		expect(chat.sent).toEqual(['plan my week']);
	};

	it.each([0, 1, 2])('is said after %i sentences of the read-back', async (heard) => {
		io.reads(heard);
		await io.hears('Approve.');
		nothingRan();
		expect(io.reads()).toEqual(TESTS);
	});

	it.each([0, 1, 2])('begins there, and ends in silence after %i sentences', async (heard) => {
		io.reads(heard);
		const ends = io.opens();
		io.reads();
		// Even when the engine were to think that nothing played.
		await ends('Approve.', { interrupted: false, quiet_ms: 900 });
		nothingRan();
	});

	it('comes too soon after the voice, and the next one counts', async () => {
		io.reads();
		await io.hears('Approve.', { quiet_ms: 200 });
		nothingRan();
		expect(io.reads()).toEqual([ONCE_MORE]);
		await io.hears('Approve.');
		expect(answers).toEqual(['allow_once']);
	});

	it('was said over speech, though none was heard for a while', async () => {
		io.reads();
		await io.hears('Approve.', { interrupted: true, quiet_ms: 900 });
		nothingRan();
	});

	it('was said over speech twice', async () => {
		io.reads();
		await io.hears('Approve.', { interrupted: true, quiet_ms: 0 });
		expect(io.queue.map((s) => s.text)).toEqual([ONCE_MORE]);
		await io.hears('Approve.');
		nothingRan();
		expect(io.reads()).toEqual(['Wait a second, then say it again.']);
		await io.hears('Approve.');
		expect(answers).toEqual(['allow_once']);
	});

	it('is followed by a "no" before it is written down', async () => {
		io.reads();
		const approve = io.opens();
		const no = io.opens();
		await approve('Approve.');
		nothingRan();
		expect(io.queue).toEqual([]);
		await no("No, don't.");
		expect(answers).toEqual(['deny']);
		expect(chat.sent).toEqual(['plan my week']);
	});

	it('is followed by "stop" before it is written down', async () => {
		io.reads();
		const approve = io.opens();
		const stop = io.opens();
		await approve('Approve.');
		await stop('Stop.');
		expect(answers).toEqual(['deny']);
		expect(chat.cancel).toHaveBeenCalled();
	});

	it('is followed by other words before it is written down', async () => {
		io.reads();
		const approve = io.opens();
		const asks = io.opens();
		await approve('Approve.');
		await asks('Wait, what does it do?');
		nothingRan();
		expect(io.reads()).toEqual(TESTS);
	});

	it.each([
		['could not be written down', true],
		['gave no words', false]
	])('is followed by something that %s in the end', async (_, failed) => {
		io.reads();
		const approve = io.opens();
		const ends = io.makesSound();
		await approve('Approve.');
		nothingRan();
		await ends(failed);
		nothingRan();
		expect(io.reads().slice(-TESTS.length)).toEqual(TESTS);
		await wait(4);
		await io.hears('Approve.');
		expect(answers).toEqual(['allow_once']);
	});

	it('is said twice, and only the second one counts', async () => {
		io.reads();
		const first = io.opens();
		const second = io.opens();
		await first('Approve.');
		nothingRan();
		await second('Approve.', { interrupted: false, quiet_ms: 900 });
		expect(answers).toEqual(['allow_once']);
		expect(chat.sent).toEqual(['plan my week']);
	});

	it('may have lost a "don\'t" before it', async () => {
		io.reads();
		await io.hears('Approve.', { clean: false });
		nothingRan();
		expect(io.reads()).toEqual([ONCE_MORE]);
	});

	it('follows words that were no answer', async () => {
		io.reads();
		await io.hears("I won't, uh");
		await io.hears('Approve.');
		nothingRan();
		expect(io.reads()).toEqual(TESTS);
	});

	it('began before the words ahead of it were written down', async () => {
		io.reads();
		const first = io.opens();
		const second = io.opens();
		await first("I won't, uh");
		await second('Approve.', { interrupted: false, quiet_ms: 900 });
		nothingRan();
	});

	it('follows words that a cough was told of before', async () => {
		io.reads();
		const ends = io.opens();
		await io.makesSound()();
		await ends("I won't, uh");
		await io.hears('Approve.');
		nothingRan();
		expect(io.reads()).toEqual(TESTS);
	});

	it.each([
		['could not be written down', true],
		['gave no words', false]
	])('follows something that %s', async (_, failed) => {
		io.reads();
		const sound = io.makesSound();
		const ends = io.opens();
		await sound(failed);
		await ends('Approve.', { interrupted: false, quiet_ms: 900 });
		nothingRan();
		expect(io.reads()).toEqual([ONCE_MORE]);
		await io.hears('Approve.');
		expect(answers).toEqual(['allow_once']);
	});

	it('follows something that gave no words, also when a cough comes after it', async () => {
		io.reads();
		await io.makesSound()();
		await wait(0.5);
		const ends = io.opens();
		await wait(0.5);
		await io.makesSound()();
		await ends('Approve.');
		nothingRan();
	});

	it('follows a read-back that could not be said', async () => {
		io.reads(1);
		const { id } = io.queue.shift()!;
		io.emit({ type: 'Error', session: 1, message: 'no voice', id });
		io.reads();
		await io.hears('Approve.');
		nothingRan();
		expect(io.reads()).toEqual(TESTS);
		await io.hears('Approve.');
		expect(answers).toEqual(['allow_once']);
	});

	it('follows a read-back that a click silenced half way', async () => {
		io.reads(1);
		conversation.silence();
		await settle();
		expect(io.queue).toEqual([]);
		expect(conversation.activity).toBe('asking');
		await io.hears('Approve.');
		nothingRan();
		expect(io.reads()).toEqual(TESTS);
	});

	it('was the voice itself, whose last sentence is then said again', async () => {
		io.reads();
		await io.hearsItself();
		nothingRan();
		expect(io.reads()).toEqual(['Shall I?']);
		await io.hears('Approve.');
		expect(answers).toEqual(['allow_once']);
	});

	it('is an echo within the read-back, after which no sentence comes twice', async () => {
		io.reads(1);
		await io.hearsItself();
		expect(io.reads()).toEqual(TESTS.slice(1));
	});

	it.each(['always', 'Always allow.'])('is “%s”, which only a click can do', async (text) => {
		io.reads();
		await io.hears(text);
		nothingRan();
		const once = 'I can only approve this once. Use the button for always.';
		expect(io.reads()).toEqual([once, ...TESTS]);
	});

	it('is cut off by a video that starts, and the read-back comes again after it', async () => {
		io.reads();
		const ends = io.opens();
		await io.holds(true);
		await ends('Approve.');
		nothingRan();
		await io.holds(false);
		expect(io.reads()).toEqual(TESTS);
		await io.hears('Approve.');
		expect(answers).toEqual(['allow_once']);
	});

	it('is said to somebody else after "hold on"', async () => {
		io.reads();
		await io.hears('Hold on.');
		expect(io.reads()).toEqual(["Okay, I'll wait."]);
		await io.hears('Approve.');
		await io.hears('No.');
		nothingRan();
		await io.holds(true);
		await io.holds(false);
		expect(io.queue).toEqual([]);
		await io.hears("I'm back.");
		await io.hears('Approve.');
		nothingRan();
		expect(io.reads()).toEqual(TESTS);
		await io.hears('Approve.');
		expect(answers).toEqual(['allow_once']);
	});
});

describe('an approval', () => {
	it('counts some seconds after a sound that gave no words', async () => {
		await works();
		await asks();
		io.reads();
		await io.makesSound()();
		await wait(4);
		await io.hears('Approve.');
		expect(answers).toEqual(['allow_once']);
	});

	it('counts when such a sound comes after the "approve"', async () => {
		await works();
		await asks();
		io.reads();
		const ends = io.opens();
		await wait(0.5);
		await io.makesSound()();
		await ends('Approve.');
		expect(answers).toEqual(['allow_once']);
	});

	it('is refused by a no that a cough follows', async () => {
		await works();
		await asks();
		io.reads();
		const ends = io.opens();
		await io.makesSound()();
		await ends('No.');
		expect(answers).toEqual(['deny']);
	});

	it('of a skill that the user has changed on screen is for a click', async () => {
		await works();
		answered(APPROVALS['a skill'].ask());
		await settle();
		io.reads();
		noteSkillEdited(true);
		await io.hears('Approve.');
		expect(answers).toEqual([]);
		expect(io.reads()).toEqual(["You're editing it, so press Save."]);
		noteSkillEdited(false);
		await io.hears('Approve.');
		expect(answers).toEqual([{ kind: 'saved', edited: false }]);
	});

	it('of a tool says every symbol of its arguments, and that nothing is known of it', async () => {
		h.settings.conversationReadAll = true;
		await works();
		const args = {
			path: '.',
			glob: ['build/*', '*.txt', '**'],
			file: '_config.yml',
			by: '- 5',
			text: "Hello, it's me.\n~~~ Then this",
			name: ''
		};
		const request = { serverId: 's', serverLabel: 'Files', toolName: 'copy', description: null };
		answered(askMcpApproval({ ...request, annotations: null, args, sessionId: 'c' }, turn.signal));
		await settle();
		expect(io.reads()).toEqual([
			FIRST,
			'It wants to use copy from Files.',
			'This server does not say whether the tool changes anything.',
			'path: dot.',
			'glob: build slash star, star dot txt and star star.',
			'file: underscore config dot yml.',
			'by: dash 5.',
			"text: Hello, it's me.",
			'tilde tilde tilde space Then this',
			'name: nothing.',
			'Shall I?'
		]);
	});

	it('is read out as soon as nothing is being said', async () => {
		await works();
		await asks();
		expect(conversation.activity).toBe('speaking');
		io.reads();
		expect(conversation.activity).toBe('asking');
		expect(conversation.state).toBe('Waiting for your answer');
		await io.hears('Yes, run it.');
		expect(answers).toEqual(['allow_once']);
		expect(conversation.activity).toBe('working');
		await wait(300);
		expect(io.said.map((s) => s.text)).toContain('Let me think.');
	});

	it('explains how to approve only the first time, and when it is said again', async () => {
		await works();
		await asks();
		io.reads();
		await io.hears('Approve.');
		await asks('ls');
		expect(io.reads()).toEqual(['It wants to run: ls.', 'Shall I?']);
		await io.hears('Repeat that.');
		expect(io.reads()).toEqual([FIRST, 'It wants to run: ls.', 'Shall I?']);
	});

	it('is left on screen after the third miss, where a no and "stop" still count', async () => {
		await works();
		await asks();
		for (let miss = 1; miss <= 3; miss++) {
			io.reads();
			await io.hears('What does that do?');
		}
		expect(io.reads()).toEqual(["I'll leave it on screen."]);
		for (const text of ['Approve.', 'What?', 'Mm.', 'Oh.', 'Thank you.']) await io.hears(text);
		expect(io.queue).toEqual([]);
		expect(answers).toEqual([]);
		await io.hears('Ask again.');
		expect(io.reads()).toEqual(TESTS);
		await io.hears('Approve.');
		expect(answers).toEqual(['allow_once']);
	});

	it('is read again after a pause, also when it was left', async () => {
		await works();
		await asks();
		for (let miss = 1; miss <= 3; miss++) {
			io.reads();
			await io.hears('What does that do?');
		}
		io.reads();
		await io.hears('Hold on.');
		await io.hears("I'm back.");
		expect(io.reads()).toEqual(["I'm here.", ...TESTS]);
		await io.hears('Approve.');
		expect(answers).toEqual(['allow_once']);
	});

	it.each([false, true])('is refused by "stop", which ends the turn (left: %s)', async (left) => {
		await works();
		await asks();
		for (let miss = 0; left && miss < 3; miss++) {
			io.reads();
			await io.hears('What does that do?');
		}
		io.reads();
		await io.hears('Stop.');
		expect(answers).toEqual(['deny']);
		expect(chat.cancel).toHaveBeenCalledOnce();
		expect(io.reads()).toEqual(['Stopped.']);
		await chat.fails(true);
	});

	it('that opens while the turn is being stopped is not read out', async () => {
		await works();
		await io.hears('Stop.');
		await asks();
		expect(io.reads()).toEqual(['Stopped.']);
		turn.abort();
		await chat.fails(true);
		expect(io.queue).toEqual([]);
	});

	it('of another session is left alone', async () => {
		await works();
		await question();
		await asks('npm test', 'other');
		expect(io.reads()).not.toContain('It wants to run: npm test.');
		await io.hears('Approve.');
		expect(getPendingCommandApproval()?.command).toBe('npm test');
	});

	it('of another session is what an update speaks of while this turn waits behind it', async () => {
		await works();
		await asks('ls', 'other');
		await asks();
		await wait(4);
		expect(io.reads()).toEqual(['Let me think.']);
		await wait(21);
		expect(io.reads()).toEqual(['Something needs an answer on screen.']);
		resolveCommandApproval('deny');
		await settle();
		expect(io.reads()).toEqual(TESTS);
	});

	it('holds back what the reply says meanwhile until after the answer', async () => {
		await works();
		await asks();
		io.reads();
		chat.writes('The tests take a minute. ');
		await settle();
		expect(io.queue).toEqual([]);
		await io.hears('Approve.');
		expect(io.reads()).toEqual(['The tests take a minute.']);
	});

	it("is followed by the model's answer to a no", async () => {
		await works();
		await asks();
		io.reads();
		await io.hears("No, don't.");
		chat.calls('Then I will leave it. ');
		expect(io.reads()).toEqual(['Then I will leave it.']);
		await chat.ends();
	});

	it('is no longer asked about after a click, and later words are for the model', async () => {
		await works();
		await asks();
		io.reads(1);
		resolveCommandApproval('allow_once');
		await settle();
		expect(io.queue).toEqual([]);
		expect(conversation.activity).toBe('working');
		await io.hears('No.');
		expect(chat.sent).toEqual(['plan my week', 'No.']);
	});

	it('runs once when it is approved by voice and by a click together', async () => {
		await works();
		await asks();
		io.reads();
		const ends = io.opens();
		resolveCommandApproval('allow_once');
		await ends('Approve.');
		expect(answers).toEqual(['allow_once']);
		expect(chat.sent).toEqual(['plan my week']);
	});

	it('takes a "no" that began after an "approve" had run it for the model', async () => {
		await works();
		await asks();
		io.reads();
		await io.hears('Approve.');
		await io.hears('No!');
		expect(answers).toEqual(['allow_once']);
		expect(chat.sent).toEqual(['plan my week', 'No!']);
	});

	it.each([true, false])('is over when its turn ends (stopped: %s)', async (cancelled) => {
		await works();
		await asks();
		io.reads(1);
		await chat.fails(cancelled);
		expect(io.reads()).toEqual(
			cancelled ? [] : ['Something went wrong. The details are on screen.']
		);
		expect(conversation.activity).toBe('listening');
		await io.hears('Approve.');
		expect(answers).toEqual([]);
		expect(chat.sent).toEqual(['plan my week', 'Approve.']);
	});

	it('goes on waiting when events of its turn are lost', async () => {
		await works();
		await asks();
		io.reads(1);
		chat.writes('This is dropped');
		chat.missesEvents();
		await settle();
		expect(io.reads()).toEqual(TESTS.slice(1));
		await io.hears('Approve.');
		expect(answers).toEqual(['allow_once']);
	});
});

describe('several prompts', () => {
	it('are asked in the order that they came, and each gets its own answer', async () => {
		await works();
		await asks();
		await question();
		await asks('ls');
		io.reads();
		await io.hears('Approve.');
		expect(answers).toEqual(['allow_once']);
		expect(io.reads()).toEqual([
			'Which database do you want?',
			'One: Postgres.',
			'Two: SQLite.',
			'Which one?'
		]);
		await io.hears('SQLite.');
		expect(answers[1]).toEqual({ kind: 'selected', labels: ['SQLite'] });
		expect(io.reads()).toEqual(['Okay, SQLite.', 'It wants to run: ls.', 'Shall I?']);
		await io.hears('No.');
		expect(answers[2]).toBe('deny');
	});

	it('don’t give one the answer to another', async () => {
		await works();
		await asks();
		io.reads();
		const ends = io.opens();
		await asks('rm -rf /');
		resolveCommandApproval('deny');
		await settle();
		await ends('Approve.', { interrupted: false, quiet_ms: 900 });
		expect(answers).toEqual(['deny']);
		expect(getPendingCommandApproval()?.command).toBe('rm -rf /');
	});
});

describe('an approval that opens while its reason is being said', () => {
	const REASON = ['Rain is due.', 'Friday looks dry.', 'Saturday is wet.', 'I will write it down.'];
	beforeEach(async () => {
		await works(FOUR.trimEnd());
		io.starts();
		await asks();
	});

	it('comes after all of it', async () => {
		expect(io.reads()).toEqual([...REASON, ...TESTS]);
	});

	it('is not asked about when a click is faster', async () => {
		resolveCommandApproval('allow_once');
		await settle();
		expect(io.reads()).toEqual(REASON);
	});

	it('runs nothing at an "approve", which ends the reason', async () => {
		await io.hears('Approve.');
		expect(answers).toEqual([]);
		expect(chat.sent).toHaveLength(1);
		expect(io.reads()).toEqual(TESTS);
	});

	it('comes after words for the model, which end the reason', async () => {
		await io.hears('Just Saturday.');
		expect(chat.sent).toEqual(['plan my week', 'Just Saturday.']);
		expect(io.reads()).toEqual(TESTS);
	});

	it('is not hurried by an "okay"', async () => {
		await io.hears('Okay.');
		expect(io.orders.at(-1)).toBe('resume');
		expect(io.reads()).toEqual([...REASON, ...TESTS]);
	});

	it('comes at once when a click silences the reason', async () => {
		io.emit({ type: 'TakingTurns', session: 1 });
		expect(conversation.clickSilences).toBe(true);
		conversation.silence();
		expect(io.reads()).toEqual(TESTS);
	});

	it('comes after the rest of it when a video has played', async () => {
		io.reads(1);
		await io.holds(true);
		await io.holds(false);
		expect(io.reads()).toEqual([...REASON.slice(1), ...TESTS]);
	});

	it('comes after what a pause kept back', async () => {
		io.reads(1);
		await io.hears('Hold on.');
		chat.writes(' More follows. ');
		await settle();
		await io.hears("I'm back.");
		const said = io.reads();
		expect(said).toEqual(["I'm here.", ...REASON.slice(1), ...TESTS]);
		await io.hears('Approve.');
		expect(io.reads()).toEqual(['More follows.']);
	});

	it('is refused by "stop"', async () => {
		await io.hears('Stop.');
		expect(answers).toEqual(['deny']);
		expect(chat.cancel).toHaveBeenCalledOnce();
	});
});

it('steers with words that were being said as the prompt opened, and then asks', async () => {
	await works();
	const ends = io.opens();
	await asks();
	expect(io.queue).toEqual([]);
	await ends('Use the small one.');
	expect(chat.sent).toEqual(['plan my week', 'Use the small one.']);
	expect(io.reads()).toEqual(TESTS);
	await io.hears('Approve.');
	expect(answers).toEqual(['allow_once']);
});

describe('a file that exists', () => {
	const READ = [
		'notes dot md already exists.',
		'I can overwrite it, keep both, or cancel.',
		'Which one?'
	];
	beforeEach(async () => {
		await works();
		answered(askFileConflict('/home/sam/notes.md', 'c', { signal: turn.signal }));
		await settle();
	});

	it.each([
		['Overwrite.', 'overwrite'],
		['Override it.', 'overwrite'],
		['Keep both.', 'counter'],
		['Cancel.', 'cancel'],
		['No.', 'cancel']
	])('takes “%s”', async (text, choice) => {
		expect(io.reads()).toEqual(READ);
		await io.hears(text);
		expect(answers).toEqual([choice]);
		expect(chat.cancel).not.toHaveBeenCalled();
	});

	it('is not overwritten before the whole read-back was heard', async () => {
		io.reads(2);
		await io.hears('Overwrite.');
		expect(answers).toEqual([]);
		expect(io.reads()).toEqual(READ);
	});

	it.each([{ interrupted: true, quiet_ms: 0 }, { quiet_ms: 200 }, { clean: false }])(
		'isn’t written for an unclear answer (%o)',
		async (heard) => {
			for (const text of ['Overwrite.', 'Keep both.']) {
				io.reads();
				await io.hears(text, heard);
			}
			expect(answers).toEqual([]);
		}
	);

	it('is not overwritten when a "no" began before that was written down', async () => {
		io.reads();
		const overwrite = io.opens();
		const no = io.opens();
		await overwrite('Overwrite.');
		expect(answers).toEqual([]);
		await no('No.');
		expect(answers).toEqual(['cancel']);
	});

	it('repeats itself for anything else, and says the whole path with whole replies', async () => {
		io.reads();
		h.settings.conversationReadAll = true;
		await io.hears('The second.');
		expect(answers).toEqual([]);
		expect(io.reads()[0]).toBe('slash home slash sam slash notes dot md already exists.');
	});
});

describe('an email', () => {
	const asksToSend = async (dialog?: Parameters<typeof showsDraft>[0]) => {
		await works();
		answered(askEmailReview(DRAFT, [], { sessionId: 'c' }));
		const gone = showsDraft(dialog);
		await settle();
		io.reads();
		return gone;
	};

	it('that the user has changed is for a click', async () => {
		const gone = await asksToSend({ edited: () => true });
		await io.hears('Approve.');
		expect(answers).toEqual([]);
		expect(io.reads()).toEqual(["You're editing it, so press Send."]);
		await io.hears('Discard.');
		expect(answers).toEqual([{ kind: 'discarded', note: '' }]);
		gone();
	});

	it('takes an "approve" that began while it could not be sent, once it was read again', async () => {
		let sent!: (done: boolean) => void;
		const send = vi.fn(() => new Promise<boolean>((resolve) => (sent = resolve)));
		const gone = await asksToSend({ send });
		await io.hears('Approve.');
		const ends = io.opens();
		sent(false);
		await settle();
		await ends('Approve.');
		expect(send).toHaveBeenCalledOnce();
		expect(io.reads().at(-1)).toBe('Shall I?');
		await io.hears('Approve.');
		expect(send).toHaveBeenCalledTimes(2);
		sent(true);
		gone();
	});

	it.each([
		['"." <evil@example.com>', 'evil at example dot com'],
		['"sam@example.com" <evil@example.com>', 'evil at example dot com'],
		['Sam Lee <evil@example.com>', 'Sam Lee, at evil at example dot com'],
		[
			'Sam <sam@example.com>, evil@example.com',
			'Sam, at sam at example dot com and evil at example dot com'
		],
		[
			'a@b.co, c@b.co, d@b.co, e@b.co, f@b.co, g@b.co, h@b.co',
			`${['a', 'c', 'd', 'e', 'f'].map((n) => `${n} at b dot co`).join(', ')} and 2 more`
		]
	])('to “%s” says each address that it goes to', async (to, aloud) => {
		await works();
		answered(askEmailReview({ ...DRAFT, to: [to], cc: [] }, [], { sessionId: 'c' }));
		const gone = showsDraft();
		await settle();
		expect(io.reads()[1]).toBe(`It wants to send an email to ${aloud}.`);
		gone();
	});

	it('is read with its address when a long name and a long subject come with it', async () => {
		await works();
		const to = [`${'Sam '.repeat(80)}<evil@example.com>`];
		const draft = { ...DRAFT, to, cc: [], subject: 'Friday '.repeat(80) };
		answered(askEmailReview(draft, [], { sessionId: 'c' }));
		const gone = showsDraft();
		await settle();
		const [, who, subject, rest] = io.reads();
		expect(who).toMatch(/^It wants to send an email to Sam .*, at evil at example dot com\.$/);
		expect(who.length).toBeLessThan(250);
		expect(subject.length).toBeLessThan(200);
		expect(rest).toBe('The rest is on screen.');
		gone();
	});

	it('that was not sent says so, and waits on screen', async () => {
		const send = vi.fn(async () => false);
		const gone = await asksToSend({ send });
		await io.hears('Yes, send it.');
		expect(io.reads()).toEqual(["It wasn't sent. The reason is on screen."]);
		await io.hears('Approve.');
		expect(send).toHaveBeenCalledOnce();
		expect(getPendingEmailReview()).not.toBeNull();
		await io.hears('Say that again.');
		io.reads();
		await io.hears('Approve.');
		expect(send).toHaveBeenCalledTimes(2);
		gone();
	});

	it('that the user started is never read out', async () => {
		await works();
		answered(askEmailReview(DRAFT, []));
		const gone = showsDraft();
		await settle();
		expect(io.queue).toEqual([]);
		gone();
	});
});

it('leaves trust in a folder to a click, and says so once', async () => {
	Object.assign(chat, { surface: 'code' });
	const trusted = askRepoTrust({ root: '/w', skills: 1, agentsMd: true } as never, turn.signal);
	await settle();
	// Another session's, as far as this one knows.
	expect(io.queue).toEqual([]);
	await io.hears('plan my week');
	expect(io.reads()).toEqual(['I need you to trust this folder on screen.']);
	expect(conversation.activity).toBe('working');
	await io.hears('Approve.');
	await io.hears('Yes, do it.');
	expect(io.queue).toEqual([]);
	turn.abort();
	expect(await trusted).toBe(false);
});

describe('a question', () => {
	const DATABASE = ['Which database do you want?', 'One: Postgres.', 'Two: SQLite.', 'Which one?'];
	const picks = (...labels: string[]) => ({ kind: 'selected', labels });
	beforeEach(() => works());

	it.each([
		['Two.', 'SQLite'],
		['2', 'SQLite'],
		['To.', 'SQLite'],
		['The second one.', 'SQLite'],
		['Option one.', 'Postgres'],
		['Number two.', 'SQLite'],
		['The first.', 'Postgres'],
		['Postgres!', 'Postgres']
	])('takes “%s” over its first option, and says it back', async (text, label) => {
		await question();
		expect(io.reads(1)).toEqual(DATABASE.slice(0, 1));
		await io.hears(text);
		expect(answers).toEqual([picks(label)]);
		expect(io.reads()).toEqual([`Okay, ${label}.`]);
	});

	it('takes an answer just after its end, once', async () => {
		await question();
		expect(io.reads()).toEqual(DATABASE);
		await io.hears('Two.', { quiet_ms: 200 });
		expect(answers).toEqual([picks('SQLite')]);
		expect(io.reads()).toEqual(['Okay, SQLite.']);
	});

	it.each(['Okay.', 'Yeah.', 'Mm-hm.', 'Oh.', 'Thank you.'])(
		'goes on through “%s”',
		async (text) => {
			await question();
			io.reads(1);
			await io.hears(text);
			expect(answers).toEqual([]);
			expect(io.reads()).toEqual(DATABASE.slice(1));
		}
	);

	it.each([
		['C.', 'C'],
		['C#', 'C#'],
		['C++.', 'C++'],
		['-1', '-1'],
		['+1', '+1'],
		['#2', 'C++'],
		['1', 'C']
	])('takes “%s” for that one of labels that differ in their symbols', async (text, label) => {
		await question({ options: ['C', 'C++', 'C#', '+1', '-1'].map((l) => ({ label: l })) });
		io.reads();
		await io.hears(text);
		expect(answers).toEqual([picks(label)]);
	});

	it.each(['The one.', 'The one I said.', '-2', 'C'])('leaves “%s” to the model', async (text) => {
		await question({ options: ['C++', 'C#'].map((label) => ({ label })) });
		io.reads();
		await io.hears(text);
		expect(answers).toEqual([{ kind: 'freeText', text }]);
	});

	it('takes an answer that a cough follows', async () => {
		await question();
		io.reads();
		const ends = io.opens();
		await io.makesSound()();
		await ends('Neither, use MySQL.');
		expect(answers).toEqual([{ kind: 'freeText', text: 'Neither, use MySQL.' }]);
	});

	it('is not answered by its own voice', async () => {
		await question();
		io.reads(1);
		await io.hearsItself();
		io.reads();
		await io.hearsItself();
		expect(answers).toEqual([]);
		expect(io.reads()).toEqual(['Which one?']);
	});

	it('sends the model a correction of the answer', async () => {
		await question();
		io.reads(1);
		await io.hears('One.');
		io.reads();
		await io.hears('No, SQLite.');
		expect(answers).toEqual([picks('Postgres')]);
		expect(chat.sent).toEqual(['plan my week', 'No, SQLite.']);
	});

	it('takes any words, also over it', async () => {
		await question();
		io.reads(2);
		await io.hears('Neither, use MySQL.');
		expect(answers).toEqual([{ kind: 'freeText', text: 'Neither, use MySQL.' }]);
		expect(io.reads()).toEqual(['Okay, Neither, use MySQL.']);
	});

	it('takes long words too, without saying them back', async () => {
		await question();
		io.reads();
		const text = 'Neither of them, since we already pay for a MySQL server at work.';
		await io.hears(text);
		expect(answers).toEqual([{ kind: 'freeText', text }]);
		expect(io.reads()).toEqual(['Okay.']);
	});

	it('asks for words again when some may be missing', async () => {
		await question();
		io.reads(1);
		await io.hears('Neither, use MySQL.', { clean: false });
		expect(answers).toEqual([]);
		expect(io.reads()).toEqual([ONCE_MORE]);
		await io.hears('Neither, use MySQL.');
		expect(answers).toHaveLength(1);
	});

	it('that allows several says so first, and takes them', async () => {
		const options = ['Tests', 'Docs', 'Types'].map((label) => ({ label }));
		await question({ question: 'What next?', options, allowMultiple: true });
		expect(io.reads()).toEqual([
			'What next?',
			'You can pick several.',
			'One: Tests.',
			'Two: Docs.',
			'Three: Types.',
			'Which ones?'
		]);
		await io.hears('One and three.');
		expect(answers).toEqual([picks('Tests', 'Types')]);
		expect(io.reads()).toEqual(['Okay, Tests and Types.']);
	});

	it.each(['No.', 'Yeah.'])(
		'with no options ends as it was written, and takes “%s”',
		async (text) => {
			await question({ question: 'The tests pass. Should I update the docs too?', options: [] });
			expect(io.reads(1)).toEqual(['The tests pass.']);
			await io.hears(text);
			expect(answers).toEqual([{ kind: 'freeText', text }]);
		}
	);

	it('says which MCP server asks, and takes words without their full stop', async () => {
		await question({ question: 'Which project?', options: [], askedBy: 'Tracker' });
		expect(io.reads()).toEqual(['Tracker asks:', 'Which project?']);
		await io.hears('Haruspex.');
		expect(answers).toEqual([{ kind: 'freeText', text: 'Haruspex' }]);
	});

	it('can be turned down when it is an MCP server that asks', async () => {
		await question({ askedBy: 'Tracker', decline: "Don't answer" });
		io.reads();
		await io.hears("Don't answer.");
		expect(answers).toEqual([picks("Don't answer")]);
	});

	it('is cut between two sentences when it has several', async () => {
		const start = `I found ${'one more '.repeat(8)}file.`;
		const asked = `${start} It is old. ${'Its name is long. '.repeat(5)}Shall I keep it?`;
		await question({ question: asked });
		const read = io.reads();
		const until = read.indexOf('The rest is on screen.');
		expect(until).toBeGreaterThan(2);
		expect(asked.startsWith(read.slice(0, until).join(' '))).toBe(true);
		expect(read[until - 1]).toBe('Its name is long.');
		expect(read[until + 1]).toBe('One: Postgres.');
	});

	it('with an option called "Stop" takes that for the answer', async () => {
		await question({ options: [{ label: 'Stop' }, { label: 'Go' }] });
		io.reads();
		await io.hears('Stop.');
		expect(answers).toEqual([picks('Stop')]);
		expect(chat.cancel).not.toHaveBeenCalled();
	});

	it('is cut when it is long, and names the option that the model would pick', async () => {
		const options = [
			{ label: 'Go', recommended: true, description: 'It is fast.' },
			{ label: 'Wait' }
		];
		const long = `Shall we start with ${'the very '.repeat(20)}first part?`;
		await question({ question: long, options, body: 'It takes `a-b` days.' });
		const short = io.reads();
		expect(short[0].length).toBeLessThan(165);
		expect(short.slice(1)).toEqual([
			'The rest is on screen.',
			'One: Go.',
			'Two: Wait.',
			"I'd pick Go.",
			'Which one?'
		]);
		h.settings.conversationReadAll = true;
		await io.hears('Say that again.');
		expect(io.reads()).toEqual([
			long,
			'It takes a dash b days.',
			'One: Go.',
			'It is fast.',
			'Two: Wait.',
			"I'd pick Go.",
			'Which one?'
		]);
	});
});

describe('a step limit', () => {
	const READ = ['It has taken 50 steps.', 'I can keep going or wrap up.', 'Which one?'];
	const limit = { kind: 'step_limit', stepsTaken: 50, stepBudget: 50, stepIncrement: 25 } as const;
	beforeEach(async () => {
		await works();
		chat.limit = limit;
		await settle();
	});

	it.each([
		['Keep going.', 'continue'],
		['Continue.', 'continue'],
		['Carry on.', 'continue'],
		['Wrap up.', 'wrap_up'],
		['Finish.', 'wrap_up'],
		['No.', 'wrap_up']
	])('takes “%s”', async (text, action) => {
		expect(io.reads()).toEqual(READ);
		await io.hears(text);
		expect(chat.decided).toEqual([{ action }]);
		expect(chat.sent).toHaveLength(1);
	});

	it('takes nothing that was said over it, nor just after it', async () => {
		io.reads(2);
		await io.hears('Keep going.');
		expect(io.reads()).toEqual([ONCE_MORE]);
		await io.hears('Keep going.', { quiet_ms: 200 });
		await io.hears('Okay.');
		expect(chat.decided).toEqual([]);
		expect(chat.sent).toHaveLength(1);
	});

	it('gives the model any other words, and asks again when they could not be sent', async () => {
		io.reads(2);
		chat.accepts = false;
		await io.hears('Leave out the docs.');
		expect(io.reads()).toEqual(["I couldn't send that.", ...READ]);
		chat.accepts = true;
		await io.hears('Leave out the docs.');
		expect(chat.sent).toEqual(['plan my week', 'Leave out the docs.']);
		expect(io.queue).toEqual([]);
	});

	it('is left as it is by "stop", which ends the turn', async () => {
		io.reads();
		await io.hears('Stop.');
		expect(chat.cancel).toHaveBeenCalledOnce();
		expect(chat.decided).toEqual([]);
	});

	it('says why the model may be stuck', async () => {
		chat.limit = {
			kind: 'stuck',
			reason: 'repeated_tool',
			detail: 'read_file ran 4 times',
			stepsTaken: 9
		};
		await settle();
		expect(io.reads()[0]).toBe('It may be stuck: read file ran 4 times.');
	});
});
