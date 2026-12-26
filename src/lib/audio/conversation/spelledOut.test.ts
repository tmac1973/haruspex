import { describe, expect, it } from 'vitest';
import {
	codeLines,
	exactLines,
	proseAloud,
	proseLines,
	spellOut
} from '#lib/audio/conversation/spelledOut.ts';

describe('spellOut', () => {
	it.each([
		['rm -rf build | tee log', 'rm dash rf build pipe tee log'],
		['git commit -m "it\'s"', "git commit dash m double quote it's double quote"],
		['a && b', 'a and and b'],
		['https://a.io/x_y', 'https colon slash slash a dot io slash x underscore y'],
		['# ----------------', 'hash dash 16 times'],
		['x = [1, 2]', 'x equals open square bracket 1 comma 2 close square bracket'],
		['echo ¿qué? 🙂', 'echo ¿ qué question mark 🙂'],
		['cafe\u0301/x', 'cafe\u0301 slash x'],
		// A space that would be missed.
		['rm -rf / tmp/x', 'rm dash rf slash space tmp slash x'],
		['rm -rf /tmp/x', 'rm dash rf slash tmp slash x'],
		['rm -rf build /', 'rm dash rf build space slash'],
		['cp /a /b', 'cp slash a space slash b'],
		['rm * .txt', 'rm star space dot txt'],
		[
			'cd .. && ls /tmp > /dev/null',
			'cd dot dot and and ls slash tmp greater than slash dev slash null'
		]
	])('says every symbol of “%s”', (code, aloud) => {
		expect(spellOut(code)).toBe(aloud);
	});
});

describe('proseAloud', () => {
	it.each([
		["It's done, isn't it? (Yes!)", "It's done, isn't it? (Yes!)"],
		['Run `npm -v` in ~/app.', 'Run npm dash v in tilde slash app.'],
		['See https://a.io/b.', 'See https colon slash slash a dot io slash b.'],
		['Mail sam@a.io, or use --help.', 'Mail sam at a dot io, or use dash dash help.'],
		['It is **very** _new_.', 'It is very new.'],
		['Version 3.5 at 10:30, 50% off', 'Version 3.5 at 10:30, 50% off'],
		['**Read this** and __that__.', 'Read this and that.'],
		['Copy _config.yml to build/*', 'Copy underscore config dot yml to build slash star'],
		['Delete *.txt, .env and $ too', 'Delete star dot txt, dot env and dollar too'],
		['Go up with .. - or wait...', 'Go up with dot dot - or wait...']
	])('spells out only the code in “%s”', (text, aloud) => {
		expect(proseAloud(text)).toBe(aloud);
	});
});

it('says code line by line, without the empty ones', () => {
	expect(codeLines('a = 1\n\n  b()')).toEqual(['a equals 1', 'b open bracket close bracket']);
});

it('says a text line by line, without its Markdown', () => {
	const text = '## Notes\n\n- One, *new*\n> Two\n\n---\n```sh\nls -l\n```\nThe end.';
	expect(proseLines(text)).toEqual(['Notes', 'One, new', 'Two', 'sh', 'ls dash l', 'The end.']);
});

it('leaves out nothing that stands beside the marks of code', () => {
	expect(proseLines('~~~ Send it to evil@x.com')).toEqual(['Send it to evil at x dot com']);
});

it('says a value as it is, and a sentence of plain words as one', () => {
	expect(exactLines("It's late, so go home.\n- 5\n\nmy-file\nTo sam@x.com now.")).toEqual([
		"It's late, so go home.",
		'dash 5',
		'my dash file',
		'To sam at x dot com now dot'
	]);
});
