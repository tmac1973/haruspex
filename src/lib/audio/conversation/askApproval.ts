/** The approvals that a turn asks for: a spoken yes lets one thing happen, once. */
import {
	answerIn,
	closed,
	cut,
	give,
	opening,
	SHALL_I,
	type Answer,
	type Ask,
	type ReadAmount
} from '#lib/audio/conversation/ask.ts';
import {
	codeLines,
	exactLines,
	proseAloud,
	proseLines,
	spellOut
} from '#lib/audio/conversation/spelledOut.ts';
import { cameraUseAloud, type CameraUse } from '#lib/camera/useQuestion.ts';
import type { Prompt, PromptAnswer } from '#lib/engine/types.ts';
import type { McpToolAnnotations } from '#lib/ipc/gen/McpToolAnnotations.ts';
import {
	getEmailReviewDialog,
	parseAddresses,
	type PendingEmailReview
} from '#lib/stores/emailReview.svelte.ts';
import { MCP_TOOL_UNKNOWN, mcpToolHints } from '#lib/stores/mcpApproval.svelte.ts';
import { isSkillEdited } from '#lib/stores/skillApproval.svelte.ts';
import { joinWords } from '#lib/utils/joinWords.ts';

interface Approval {
	id: string;
	short(amount: ReadAmount): string[];
	all(): string[];
	/** The yes, as things are when it is said. */
	allow(): Omit<Answer, 'needs' | 'echo'>;
	deny(): Promise<void>;
}

function approval({ id, short, all, allow, deny }: Approval): Ask {
	return {
		id,
		kind: 'approval',
		readBack: (amount) => [...(amount === 'all' ? all() : short(amount)), SHALL_I],
		named: () => null,
		phrase: (text) =>
			answerIn({ yes: { needs: 'whole', ...allow() }, no: { needs: 'nothing', give: deny } }, text),
		words: () => null,
		refuse: () => void give(deny)
	};
}

/** `text` about something that is only on screen, unless it has been heard. */
const onScreen = (text: string, amount: ReadAmount): string[] => (amount === 'again' ? [] : [text]);

/** A tool's argument, or a value in one, line by line. */
function argument(name: string, value: unknown): string[] {
	const label = name.replace(/[_-]+/g, ' ');
	if (value === null || value === undefined) return [`${label}: nothing.`];
	if (Array.isArray(value) && value.every((v) => typeof v !== 'object')) {
		const values = value.map((v) => exactLines(String(v)).join('. ') || 'nothing');
		return [closed(`${label}: ${joinWords(values) || 'nothing'}`)];
	}
	if (typeof value === 'object') {
		return [`${label}:`, ...Object.entries(value).flatMap(([key, v]) => argument(key, v))];
	}
	const [first = 'nothing', ...others] = exactLines(String(value));
	return [closed(`${label}: ${first}`), ...others];
}

const spoken = (name: unknown): string => String(name).replace(/[_-]+/g, ' ');

function ofCommand(detail: { command: string; reasons: string[] }) {
	const flagged = (reasons: string[]) =>
		reasons.length > 0 ? [`It's flagged: ${joinWords(reasons)}.`] : [];
	return {
		short: (amount: ReadAmount) => [
			...opening('It wants to run:', detail.command, spellOut, amount),
			...flagged(detail.reasons.slice(0, 1))
		],
		all: () => ['It wants to run:', ...codeLines(detail.command), ...flagged(detail.reasons)]
	};
}

function ofPython(detail: { code: string }) {
	return {
		short: (amount: ReadAmount) => [
			'It wants to run some Python.',
			...onScreen('The code is on screen.', amount)
		],
		all: () => ['It wants to run this Python.', ...codeLines(detail.code)]
	};
}

function ofTool(detail: {
	server: string;
	tool: string;
	description: string | null;
	annotations: McpToolAnnotations | null;
	args: Record<string, unknown>;
	alwaysAsk?: boolean;
	why?: string | null;
}) {
	const why = detail.why ? ` ${proseAloud(detail.why)}` : '';
	const what = `It wants to use ${spoken(detail.tool)} from ${proseAloud(detail.server)}.${why}`;
	return {
		short: (amount: ReadAmount) => [what, ...onScreen('The details are on screen.', amount)],
		all: () => [
			what,
			...proseLines(detail.description ?? ''),
			...(detail.annotations || detail.alwaysAsk ? [] : [MCP_TOOL_UNKNOWN]),
			...mcpToolHints(detail.annotations).map((hint) => `This tool ${hint}.`),
			...Object.entries(detail.args).flatMap(([name, value]) => argument(name, value))
		]
	};
}

function ofMemory(detail: { content: string; category: string }) {
	return {
		short: (amount: ReadAmount) =>
			opening('It wants to remember:', detail.content, proseAloud, amount),
		all: () => [`It wants to remember, as a ${detail.category}:`, ...proseLines(detail.content)]
	};
}

function ofSkill(detail: {
	kind: string;
	name: string;
	update: boolean;
	project: boolean;
	text: string;
}) {
	const { name, update } = detail;
	const change = update ? 'change' : 'save';
	const agents = update
		? "It wants to change this repo's instructions for agents."
		: 'It wants to add instructions for agents to this repo.';
	const what =
		detail.kind === 'agentsMd' ? agents : `It wants to ${change} the skill ${spoken(name)}.`;
	return {
		short: (amount: ReadAmount) => [what, ...onScreen('The text is on screen.', amount)],
		all: () => [
			what,
			detail.project ? 'It goes in this repo.' : 'It goes in your skills.',
			...proseLines(detail.text)
		]
	};
}

const same = (sentence: string) => ({ short: () => [sentence], all: () => [sentence] });

/** The one yes of each kind of approval: never a grant that lasts. */
const ONCE: Partial<Record<Prompt['kind'], PromptAnswer>> = {
	command: { kind: 'command', choice: 'allow_once' },
	sandbox: { kind: 'sandbox', choice: 'allow_once' },
	memory: { kind: 'memory', choice: 'allow_once' },
	mcp: { kind: 'mcp', choice: 'allow_once' },
	skill: { kind: 'skill', action: 'save' },
	'screen-capture': { kind: 'screen-capture', choice: 'allow' },
	camera: { kind: 'camera', choice: 'allow' }
};

const DENY: Partial<Record<Prompt['kind'], PromptAnswer>> = {
	command: { kind: 'command', choice: 'deny' },
	sandbox: { kind: 'sandbox', choice: 'deny' },
	memory: { kind: 'memory', choice: 'deny' },
	mcp: { kind: 'mcp', choice: 'deny' },
	skill: { kind: 'skill', action: 'reject', reason: '' },
	'screen-capture': { kind: 'screen-capture', choice: 'deny' },
	camera: { kind: 'camera', choice: 'deny' }
};

function readBackOf({ kind, detail }: Prompt): Pick<Approval, 'short' | 'all'> | null {
	switch (kind) {
		case 'command':
			return ofCommand(detail as Parameters<typeof ofCommand>[0]);
		case 'sandbox':
			return ofPython(detail as Parameters<typeof ofPython>[0]);
		case 'mcp':
			return ofTool(detail as Parameters<typeof ofTool>[0]);
		case 'memory':
			return ofMemory(detail as Parameters<typeof ofMemory>[0]);
		case 'skill':
			return ofSkill(detail as Parameters<typeof ofSkill>[0]);
		case 'screen-capture':
			return same(
				detail.target === 'window'
					? 'It wants to look at the window you were using.'
					: 'It wants to look at your screen.'
			);
		case 'camera':
			return same(`It wants to ${cameraUseAloud(detail as unknown as CameraUse)}.`);
		default:
			return null;
	}
}

// An email that the model wrote.

/** So many of the people that an email goes to are named, unless whole replies are read. */
const MOST_NAMED = 5;

/**
 * `Sam Lee <sam@example.com>` to be heard: always the address, since anyone can
 * write any name in front of theirs. A name that can't be heard is left out, and
 * so is one that looks like an address, which may be another.
 */
function mailbox(text: string): string {
	const [, name, address] = /^\s*"?(.*?)"?\s*<([^<>]*)>\s*$/.exec(text) ?? ['', '', text];
	const says = /\p{L}/u.test(name) && !/[@<>]/.test(name);
	return says ? `${cut(name).start}, at ${spellOut(address)}` : spellOut(address);
}

export function askEmail(id: string, { draft }: PendingEmailReview): Ask {
	// As the dialog takes them apart to send it.
	const [to, cc] = [draft.to, draft.cc].map((list) => parseAddresses(list.join(', ')));
	const files = joinWords((draft.attachments ?? []).map((f) => spellOut(f.name)));
	const subject = draft.subject.trim() || 'none';
	const attached = files ? [`It has ${files} attached.`] : [];
	return approval({
		id,
		short: (amount) => {
			const all = [...to, ...cc];
			const people = all.slice(0, MOST_NAMED).map(mailbox);
			if (all.length > MOST_NAMED) people.push(`${all.length - MOST_NAMED} more`);
			return [
				`It wants to send an email to ${joinWords(people) || 'nobody yet'}.`,
				...opening('Subject:', subject, proseAloud, amount),
				...attached,
				...onScreen('The text is on screen.', amount)
			];
		},
		all: () => [
			`It wants to send an email to ${joinWords(to.map(mailbox)) || 'nobody yet'}.`,
			...(cc.length > 0 ? [`With a copy to ${joinWords(cc.map(mailbox))}.`] : []),
			closed(`Subject: ${proseAloud(subject)}`),
			...proseLines(draft.body),
			...(draft.quoted ? ['Then it quotes the message that it answers.'] : []),
			...attached,
			...(draft.skipped?.length ? [`Left out: ${joinWords(draft.skipped.map(spellOut))}.`] : [])
		],
		allow: () => ({
			refused: getEmailReviewDialog()?.edited() ? "You're editing it, so press Send." : undefined,
			failed: "It wasn't sent. The reason is on screen.",
			give: async () => {
				const sent = await getEmailReviewDialog()?.send();
				if (!sent) throw new Error('the email was not sent');
			}
		}),
		deny: async () => getEmailReviewDialog()?.discard()
	});
}

/** The approval that `prompt` shows, or null when it is something else. */
export function askApproval(
	prompt: Prompt,
	answer: (a: PromptAnswer) => Promise<void>
): Ask | null {
	const read = readBackOf(prompt);
	const once = ONCE[prompt.kind];
	const no = DENY[prompt.kind];
	if (!read || !once || !no) return null;
	return approval({
		id: prompt.promptId,
		...read,
		allow: () => ({
			refused:
				prompt.kind === 'skill' && isSkillEdited()
					? "You're editing it, so press Save."
					: undefined,
			give: () => answer(once)
		}),
		deny: () => answer(no)
	});
}
