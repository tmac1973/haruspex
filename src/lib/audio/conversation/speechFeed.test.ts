import { describe, expect, it } from 'vitest';
import { stripMarkdownForTTS } from '#lib/markdown.ts';
// What three models answered to "compare three laptops" on 2026-12-25, spoken but for `hy41Typed`.
import replies from './fixtures/live-replies.json';
import { SpeechFeed, type ReadAmount } from './speechFeed';

const READS: ReadAmount[] = ['opening', 'short', 'all'];

function listen(read: ReadAmount, tablesByColumn?: boolean) {
	const said: string[] = [];
	const feed = new SpeechFeed({ read, tablesByColumn, onSentence: (text) => said.push(text) });
	/** What was said since the last time. */
	const heard = () => said.splice(0);
	return { feed, heard };
}

/** What is said of a reply whose model calls gave `rounds`. */
function say(read: ReadAmount, ...rounds: string[]): string[] {
	const { feed, heard } = listen(read);
	for (const [i, round] of rounds.entries()) {
		if (i > 0) feed.roundEnd();
		feed.push(round);
	}
	feed.finish();
	return heard();
}

const words = (text: string) => text.match(/[\p{L}\p{N}]+/gu) ?? [];
const TABLE = '| Laptop | Weight |\n|---|---|\n| Air | 1.23 kg |\n| XPS | 1.0 kg |';
const TEN = Array.from({ length: 10 }, (_, i) => `This is sentence number ${i + 1}.`);

describe('sentences', () => {
	it.each([
		['Use version 0.3.4. It fixes that.', ['Use version 0.3.4.', 'It fixes that.']],
		['Pick a light one, e.g. this one.', ['Pick a light one, e.g. this one.']],
		[
			'Ask Dr. Lee, Mrs. Roy, etc. about Apple vs. Dell (i.e. both). They know St. John well.',
			['Ask Dr. Lee, Mrs. Roy, etc. about Apple vs. Dell (i.e. both).', 'They know St. John well.']
		],
		['It opened on the 1st. We went there.', ['It opened on the 1st.', 'We went there.']],
		[
			'Did it work at last? It did, finally! Well, almost… There is more.',
			['Did it work at last?', 'It did, finally!', 'Well, almost…', 'There is more.']
		]
	])('splits %j', (text, sentences) => {
		expect(say('all', text)).toEqual(sentences);
	});

	it('gives a sentence once white space follows it, before the next is written', () => {
		const { feed, heard } = listen('opening');
		feed.push('It will rain on Saturday.');
		expect(heard()).toEqual([]);
		feed.push(' Sun');
		expect(heard()).toEqual(['It will rain on Saturday.']);
	});

	it('waits for the next line only when this one may be the header of a table', () => {
		const { feed, heard } = listen('opening');
		feed.push('Count them with `ls | wc -l` here. Then');
		expect(heard()).toEqual(['Count them with ls | wc -l here.']);
		feed.push(' tell me.\nLaptop | Weight. Kg ');
		expect(heard()).toEqual(['Then tell me.']);
		feed.push('\n--- | ---\nAir | 1.23');
		feed.finish();
		expect(heard()).toEqual([]);
	});

	it('ends a paragraph without a full stop, and reads on over a line break', () => {
		expect(say('all', 'The weather this\nweekend\n\nIt will rain on Saturday')).toEqual([
			'The weather this weekend.',
			'It will rain on Saturday.'
		]);
	});

	it('pauses at a line break that the author made', () => {
		expect(say('all', 'Roses are red  \nViolets are blue')).toEqual([
			'Roses are red. Violets are blue.'
		]);
	});

	it('joins a short sentence to the next, unless it is all there is', () => {
		expect(say('opening', 'Yes. It will rain on Saturday.')).toEqual([
			'Yes. It will rain on Saturday.'
		]);
		expect(say('opening', 'Sure!\n\nIt will rain on Saturday.')).toEqual([
			'Sure! It will rain on Saturday.'
		]);
		expect(say('opening', 'Yes.')).toEqual(['Yes.']);
		expect(say('opening', 'Yes.\n\n- It will rain.')).toEqual(['Yes.']);
		expect(say('opening', 'Okay.', 'It will rain on Saturday.')).toEqual([
			'Okay.',
			'It will rain on Saturday.'
		]);
	});

	it('leaves the markup out, also when it spans two sentences', () => {
		expect(
			say('all', '**The Air is light. The XPS is lighter.** Run `git add . && git commit` *now*.')
		).toEqual(['The Air is light.', 'The XPS is lighter.', 'Run git add. && git commit now.']);
		expect(say('all', 'Read [Mr. Lee. A life](https://example.com/a) first. Then ask me.')).toEqual(
			['Read Mr. Lee. A life first.', 'Then ask me.']
		);
	});

	it('does not wait past the paragraph for a code span or link that never closes', () => {
		expect(say('all', 'It is 5` long. That is [short. The end is here.\n\nNext one here.')).toEqual(
			['It is 5` long.', 'That is [short.', 'The end is here.', 'Next one here.']
		);
	});

	it('says nothing for a picture or a line of symbols', () => {
		expect(say('all', '![plot](haruspex-img://a1)\n\n---\n\n🎉\n\nIt is done now.')).toEqual([
			'It is done now.'
		]);
	});
});

describe('what is never said', () => {
	it('drops reasoning, also when its tags are split', () => {
		const { feed, heard } = listen('all');
		for (const delta of ['<th', 'ink>Do they mean Halifax? Yes.', '</thi', 'nk>It is ', 'sunny.']) {
			feed.push(delta);
		}
		feed.finish();
		expect(heard()).toEqual(['It is sunny.']);
	});

	it('drops reasoning that never ended', () => {
		expect(say('all', 'Let me think. <think>Is it Halifax? It is.')).toEqual(['Let me think.']);
	});

	it('drops a tool call written as text, whole or cut off', () => {
		const call = '<tool_call>{"name": "web_search. Now."}</tool_call>';
		expect(say('all', `Let me look that up. ${call}`)).toEqual(['Let me look that up.']);
		expect(say('all', 'Let me look that up.\n<function=web_search>\nweather. Now')).toEqual([
			'Let me look that up.'
		]);
	});

	it('keeps a "<" that starts no tag', () => {
		expect(say('all', 'It holds when a < b. It ends in <t')).toEqual([
			'It holds when a < b.',
			'It ends in <t.'
		]);
	});

	it.each(READS)('never says a fence split across deltas (%s)', (read) => {
		const { feed, heard } = listen(read);
		for (const delta of ['Run this now:\n\n`', '``ba', 'sh\nnpm run. Test.\n', '\nls\n``', '`\n']) {
			feed.push(delta);
		}
		feed.push('\nThat is all of it.');
		feed.finish();
		const said = heard();
		expect(said[0]).toBe('Run this now:');
		expect(said.join(' ')).not.toMatch(/npm|ls|bash|`/);
	});
});

describe('pieces', () => {
	const awkward = [
		'Sure!\n\n> Quoted here. **Bold. Two.**\n\n1. First thing\n   goes on. Then `a. b`.\n\n   More of it.',
		'2. Second\n   ```js\n   const a = 1. + 2;\n\n   ```\n   - [ ] nested one\n\nIn the year\n1984. It was cold.',
		'Before a | b. After it.\nA line first. Laptop | Weight\n--- | ---\nAir | 1.23 kg\nAfter the table.',
		'Title here\n===\n#hashtag and # 5\n\n    indented code\n\n    more of it\nThe end. ***\n~~~\nnever closed. Here'
	].join('\n\n');
	const titled = [
		'It is Saturn. **Not so. Dr. Lee** knows.',
		'**Weight**',
		'- one\n- two',
		'**Step 1. Go**\nand on. **Bold\nover two. Lines** end. So.',
		'__Yes__',
		'Sources: [A. B](https://a.org), [C | D](https://c.org). More.',
		'## Sources',
		'1. [E](https://e.org)\n2. [F](https://f.org)',
		'**Table:**\n| a | b |\n|---|---|\n| 1 | 2 |',
		'**Never closed. It goes on.\n\n**End**'
	].join('\n\n');
	const all = {
		...replies,
		awkward,
		titled,
		thought: `<think>Hm. Ha.</think>${replies.qwen9bLists}`
	};

	it.each(Object.entries(all))(
		'gives the same sentences whatever pieces %s comes in',
		(_, text) => {
			for (const read of READS) {
				const whole = say(read, text);
				for (const pieces of [text.split(/(?<=\s)/), [...text], text.match(/[^]{1,7}/g) ?? []]) {
					const { feed, heard } = listen(read);
					for (const piece of pieces) feed.push(piece);
					feed.finish();
					expect(heard()).toEqual(whole);
				}
			}
		}
	);
});

const SOURCES = 'Sources: [NASA. Planets](https://nasa.gov/a_(b)) and [ESA](https://esa.int).';

describe('titles of bold text', () => {
	const bikes = 'Both steer into the fall.\n\n**Bicycle**\n\n- The rider leans.\n- It is light.';

	it('are for the screen, like the block below them', () => {
		expect(say('opening', bikes)).toEqual(['Both steer into the fall.']);
		expect(say('opening', bikes.replace('**\n\n', ':**\n'))).toEqual(['Both steer into the fall.']);
		expect(say('opening', `It is Saturn, by far.\n\n__Dr. Lee's 2. list__:\n\n${TABLE}`)).toEqual([
			'It is Saturn, by far.'
		]);
		expect(say('opening', 'Run it like this.\n\n**In a shell**\n```\nls\n```')).toEqual([
			'Run it like this.'
		]);
		expect(say('short', bikes)).toEqual([
			'Both steer into the fall.',
			'The rider leans.',
			'It is light.'
		]);
	});

	it('are said when they may be the answer', () => {
		expect(say('opening', '**Yes, both**\n\n- The rider leans.')).toEqual(['Yes, both.']);
		expect(say('opening', 'The answer is easy.\n\n**42**')).toEqual(['The answer is easy.', '42.']);
		expect(say('opening', 'Look here first.\n\n**Bicycle**\n\nIt is light. It is fast.')).toEqual([
			'Look here first.',
			'Bicycle. It is light.',
			'It is fast.'
		]);
		const sentence = 'Look here first.\n\n**The rider has to lean.**\n\n- It is light.';
		expect(say('opening', sentence)).toEqual(['Look here first.', 'The rider has to lean.']);
	});

	it('are read with the rest, in their place', () => {
		const { feed, heard } = listen('opening');
		feed.push(bikes);
		feed.finish();
		heard();
		expect(feed.readRest()).toBe(true);
		expect(heard()).toEqual(['Bicycle. The rider leans.', 'It is light.']);
		expect(say('all', bikes)).toEqual([
			'Both steer into the fall.',
			'Bicycle. The rider leans.',
			'It is light.'
		]);
	});

	it('hold up no sentence once the bold text has closed', () => {
		const { feed, heard } = listen('opening');
		feed.push('**It is light. It is also fast.** ');
		expect(heard()).toEqual(['It is light.', 'It is also fast.']);
	});
});

describe('sources', () => {
	const NAMES = '[NASA](https://nasa.gov), [ESA](https://esa.int)';

	it.each([
		['in a paragraph', `\n\n${SOURCES}`],
		['at the end of one', ` ${SOURCES}`],
		['without a label', `\n\n${NAMES}`],
		['in brackets', ' ([NASA](https://nasa.gov))'],
		['under a heading', `\n\n## Sources\n\n${NAMES}`],
		['under a title', '\n\n**Sources**\n\n[NASA](https://nasa.gov)'],
		['in a list', '\n\nSources:\n\n- [NASA](https://nasa.gov)\n- [ESA](https://esa.int)'],
		['in German', '\n\nQuellen: [NASA](https://nasa.gov) und [ESA](https://esa.int).']
	])('are not said %s', (_, sources) => {
		for (const read of ['opening', 'short'] as const) {
			expect(say(read, `It is Saturn, by far.${sources}`)).toEqual(['It is Saturn, by far.']);
		}
		expect(say('all', `It is Saturn, by far.${sources}`).join(' ')).toContain('NASA');
	});

	it('leave what comes after them to be said', () => {
		const reply = `It is Saturn, by far.\n\n${SOURCES}\n\nDo you want the others too?`;
		const said = ['It is Saturn, by far.', 'Do you want the others too?'];
		expect(say('opening', reply)).toEqual(said);
		expect(say('short', reply)).toEqual(said);
	});

	it('are read with the rest', () => {
		const { feed, heard } = listen('opening');
		feed.push(`It is Saturn, by far.\n\n${SOURCES}`);
		feed.finish();
		expect(heard()).toEqual(['It is Saturn, by far.']);
		expect(feed.readRest()).toBe(true);
		expect(heard()).toEqual(['Sources: NASA. Planets and ESA.']);
	});

	it('are on screen when the reply is nothing else', () => {
		for (const reply of [SOURCES, NAMES]) {
			expect(say('opening', reply)).toEqual(["It's on screen."]);
			expect(say('short', reply)).toEqual(["It's on screen."]);
		}
	});

	it('add no remark after three sentences', () => {
		const three = TEN.slice(0, 3);
		expect(say('short', `${three.join(' ')}\n\n${SOURCES}`)).toEqual(three);
	});
});

describe('opening', () => {
	it('ends before the table or the list of a real reply', () => {
		expect(say('opening', replies.hy41Unfinished)).toEqual([
			'The MacBook Air 13 is the only one I could verify, and its official battery and weight numbers make it the best fit for your priorities so far.',
			'I couldn’t finish verifying the current Dell XPS 13 or ThinkPad X1 Carbon because live search was rate-limited and their pages blocked.',
			'Details and the unfinished parts are on screen.'
		]);
		expect(say('opening', replies.hy41Compared)).toEqual([
			'For battery life and weight, the ThinkPad X1 Carbon Gen 14 wins overall: about 25 hours in testing at roughly 2.2 pounds in its OLED configuration.',
			'The Dell XPS 13 is the best value at 2.2 pounds with around 14 to 15 hours, while the MacBook Air 13 is the heaviest at 2.7 pounds despite a solid 18 hours.',
			'Full numbers and configuration caveats are on screen.'
		]);
		expect(say('opening', replies.qwen9bLists)).toEqual([
			'I found recent reviews for all three laptops from 2025–2026.',
			"Here's how they stack up for battery life and weight.",
			'Battery life estimates (based on mixed use: web, office apps, streaming):'
		]);
	});

	it('ends with the paragraph that says that there is more on screen', () => {
		const opening = [
			'It stays up because it steers into the fall.',
			'The fuller explanation is on screen.'
		];
		const rest = 'The core idea is that it is an inverted pendulum.\n\n**What helps**\n\n- Trail';
		expect(say('opening', `${opening.join(' ')}\n\n${rest}`)).toEqual(opening);
		expect(say('opening', `The code is on your screen. It takes a name.\n\n${rest}`)).toEqual([
			'The code is on your screen.',
			'It takes a name.'
		]);
		// A remark before a tool call doesn't silence the answer.
		expect(
			say('opening', 'I will put a table on the screen.', 'All of it fits.\n\nIt is long.')
		).toEqual(['I will put a table on the screen.', 'All of it fits.', 'It is long.']);
	});

	it('goes on after a paragraph that says nothing of a screen', () => {
		const reply = 'It steers into the fall.\n\nSpeed helps it too.';
		expect(say('opening', reply)).toEqual(['It steers into the fall.', 'Speed helps it too.']);
	});

	it('says all of a reply that has no block', () => {
		const said = say('opening', replies.qwen9bAsksBack);
		expect(said).toHaveLength(2);
		expect(words(said.join(' '))).toEqual(words(replies.qwen9bAsksBack));
	});

	it('passes over a heading, list or code that comes first', () => {
		expect(say('opening', '## Result\n\nAll tests pass now.')).toEqual(['All tests pass now.']);
		expect(say('opening', '- one\n- two\n\nAll tests pass now.\n\n- three')).toEqual([
			'All tests pass now.'
		]);
		expect(say('opening', '```\nls\n```\nAll tests pass now.')).toEqual(['All tests pass now.']);
	});

	it.each([
		['a list', '- one thing\n- another thing'],
		['a table', TABLE],
		['code', '```\nls\n```'],
		['a heading', '## The result']
	])('says where the answer is when it is only %s', (_, reply) => {
		expect(say('opening', reply)).toEqual(["It's on screen."]);
		expect(say('opening', 'Let me have a look.', reply)).toEqual([
			'Let me have a look.',
			"It's on screen."
		]);
	});

	it('gives no remark for a table', () => {
		expect(say('opening', `Here they are now.\n\n${TABLE}\n\nAnd here.\n\n${TABLE}`)).toEqual([
			'Here they are now.'
		]);
	});

	it('still speaks the answer after a list in a remark', () => {
		expect(say('opening', 'I will check these:\n- one\n- two', 'All tests pass now.')).toEqual([
			'I will check these:',
			'All tests pass now.'
		]);
	});

	it('speaks a paragraph before a table without the table header', () => {
		expect(say('opening', `Here they are now:\n${TABLE}`)).toEqual(['Here they are now:']);
	});
});

describe('short', () => {
	it('gives three sentences and says that there is more', () => {
		const three = [...TEN.slice(0, 3), 'The rest is on screen.'];
		expect(say('short', TEN.join(' '))).toEqual(three);
		const remarks = ['Let me look at it.', 'I found the file now.', 'I will run the tests.'];
		expect(say('short', ...remarks, TEN.join(' '))).toEqual([...remarks, ...three]);
	});

	it('adds nothing to a reply of three sentences', () => {
		expect(say('short', TEN.slice(0, 3).join(' '))).toEqual(TEN.slice(0, 3));
	});

	it('counts list items as sentences and passes over headings', () => {
		expect(
			say('short', '## Result\n\nTwo tests failed:\n- the parser test\n- the server test')
		).toEqual(['Two tests failed:', 'the parser test.', 'the server test.']);
		expect(say('short', '## The result')).toEqual(["It's on screen."]);
	});

	it('says once that there is a table, and once that there is code', () => {
		const code = '```\nls\n```';
		expect(
			say('short', `Here they are now.\n\n${TABLE}\n\n${code}\n\n${TABLE}\n\n${code}`)
		).toEqual(['Here they are now.', "There's a table on screen.", "There's code on screen."]);
		expect(say('short', code)).toEqual(["There's code on screen."]);
	});

	it('says that there is more for a table after three sentences', () => {
		expect(say('short', `${TEN.slice(0, 3).join(' ')}\n\n${TABLE}`)).toEqual([
			...TEN.slice(0, 3),
			'The rest is on screen.'
		]);
	});
});

describe('all', () => {
	it.each(Object.entries(replies))('says every word of %s once, as F3 does', (_, reply) => {
		const said = say('all', reply);
		expect(words(said.join(' '))).toEqual(words(stripMarkdownForTTS(reply)));
		expect(said.join(' ')).not.toMatch(/\||\*\*|#|https?:/);
	});

	it('says each heading, list item and cell as a sentence', () => {
		expect(
			say('all', `## The weights\n\n${TABLE}\n\n1. Pick the lightest one\n2. Or the cheapest one`)
		).toEqual([
			'The weights.',
			'Weight. Air: 1.23 kg.',
			'XPS: 1.0 kg.',
			'Pick the lightest one.',
			'Or the cheapest one.'
		]);
	});

	it('loses no line that stands right after a table, or before one', () => {
		expect(say('all', `Here they are now:\n${TABLE}\nThe XPS is lighter.`)).toEqual([
			'Here they are now:',
			'Weight. Air: 1.23 kg.',
			'XPS: 1.0 kg.',
			'The XPS is lighter.'
		]);
	});

	it('reads a table by row when the user reads them so', () => {
		const { feed, heard } = listen('all', false);
		feed.push(TABLE);
		feed.finish();
		expect(heard()).toEqual(['Laptop Weight.', 'Air 1.23 kg.', 'XPS 1.0 kg.']);
	});

	it('gives only the length of code', () => {
		const code = Array.from({ length: 12 }, (_, i) => (i === 5 ? '' : `line(${i});`)).join('\n');
		expect(say('all', `Run this now:\n\n\`\`\`js\n${code}\n\`\`\`\n\nThat is all of it.`)).toEqual([
			'Run this now:',
			'There are 12 lines of code here.',
			'That is all of it.'
		]);
		expect(say('all', '```\nls\n```')).toEqual(['There is 1 line of code here.']);
	});
});

describe('readRest', () => {
	it('says what came after the paragraph that says that there is more on screen', () => {
		const { feed, heard } = listen('opening');
		feed.push('It steers. The rest is on screen.\n\nSpeed helps it too.\n\n');
		expect(heard()).toEqual(['It steers. The rest is on screen.']);
		expect(feed.readRest()).toBe(true);
		expect(heard()).toEqual(['Speed helps it too.']);
	});

	it.each(['hy41Unfinished', 'hy41Compared', 'hy41Typed', 'qwen9bLists'] as const)(
		'gives the rest of %s once, after its opening',
		(name) => {
			const { feed, heard } = listen('opening');
			feed.push(replies[name]);
			feed.finish();
			const opening = heard();
			expect(feed.readRest()).toBe(true);
			const rest = heard();
			const all = say('all', replies[name]);
			// The typed one starts with a heading, which the opening passes over.
			const before = name === 'hy41Typed' ? 1 : 0;
			expect([...rest.slice(0, before), ...opening, ...rest.slice(before)]).toEqual(all);
			expect(feed.readRest()).toBe(false);
			expect(heard()).toEqual([]);
		}
	);

	it('gives the rest of a short reply', () => {
		const { feed, heard } = listen('short');
		feed.push(`${TEN.join(' ')}\n\n${TABLE}\n\n\`\`\`\nls\n\`\`\``);
		feed.finish();
		heard();
		expect(feed.readRest()).toBe(true);
		expect(heard()).toEqual([
			...TEN.slice(3),
			'Weight. Air: 1.23 kg.',
			'XPS: 1.0 kg.',
			'There is 1 line of code here.'
		]);
	});

	it('goes on with what still streams, in the middle of a table', () => {
		const { feed, heard } = listen('opening');
		const cut = TABLE.indexOf('1.23');
		feed.push(`Here they are now.\n\n- first item here\n\n${TABLE.slice(0, cut)}`);
		expect(heard()).toEqual(['Here they are now.']);
		expect(feed.readRest()).toBe(true);
		expect(heard()).toEqual(['first item here.']);
		feed.push(`${TABLE.slice(cut)}\n\nThe XPS is the lightest. `);
		expect(heard()).toEqual(['Weight. Air: 1.23 kg.', 'XPS: 1.0 kg.', 'The XPS is the lightest.']);
		expect(feed.readRest()).toBe(false);
		feed.roundEnd();
		feed.push(`${TABLE}\n`);
		feed.finish();
		expect(heard()).toEqual(['Weight. Air: 1.23 kg.', 'XPS: 1.0 kg.']);
	});

	it('knows that a block still open is kept back', () => {
		const { feed, heard } = listen('opening');
		feed.push('Here they are now.\n\n- the first');
		heard();
		expect(feed.readRest()).toBe(true);
		feed.push(' item\n- the second item');
		feed.finish();
		expect(heard()).toEqual(['the first item.', 'the second item.']);
	});

	it('is false, and changes nothing, when nothing was kept back', () => {
		const { feed, heard } = listen('opening');
		expect(feed.readRest()).toBe(false);
		feed.push('It is sunny today. And tomor');
		expect(feed.readRest()).toBe(false);
		feed.push(`row it will rain.\n\n${TABLE}`);
		feed.finish();
		expect(heard()).toEqual(['It is sunny today.', 'And tomorrow it will rain.']);

		const whole = listen('all');
		whole.feed.push(replies.hy41Compared);
		whole.feed.finish();
		expect(whole.feed.readRest()).toBe(false);
	});
});

describe('the end', () => {
	it('gives nothing twice, and takes nothing after it', () => {
		const { feed, heard } = listen('opening');
		feed.push('- one thing');
		feed.roundEnd();
		feed.roundEnd();
		feed.finish();
		feed.finish();
		feed.push('Too late for this.');
		feed.roundEnd();
		expect(heard()).toEqual(["It's on screen."]);
	});
});
