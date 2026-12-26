/**
 * Text that must be heard as it is, such as a command to approve: the symbols
 * that a voice skips are written as words.
 */

const NAMES: Record<string, string> = {
	'-': 'dash',
	'/': 'slash',
	'\\': 'backslash',
	'|': 'pipe',
	'.': 'dot',
	',': 'comma',
	':': 'colon',
	';': 'semicolon',
	'=': 'equals',
	'+': 'plus',
	'*': 'star',
	'&': 'and',
	'<': 'less than',
	'>': 'greater than',
	'~': 'tilde',
	_: 'underscore',
	'@': 'at',
	'#': 'hash',
	$: 'dollar',
	'%': 'percent',
	'^': 'caret',
	'!': 'bang',
	'?': 'question mark',
	"'": 'quote',
	'"': 'double quote',
	'`': 'backtick',
	'(': 'open bracket',
	')': 'close bracket',
	'[': 'open square bracket',
	']': 'close square bracket',
	'{': 'open brace',
	'}': 'close brace'
};

/** From so many of one symbol on, their number is said. */
const MANY = 4;

function symbolsAloud(word: string): string {
	return word
		.replace(/([^\p{L}\p{M}\p{N}\s])\1*/gu, (run, symbol: string, at: number) => {
			const apostrophe = symbol === "'" && /\p{L}/u.test(word[at - 1] ?? '');
			if (apostrophe && /\p{L}/u.test(word[at + 1] ?? '')) return run;
			const name = NAMES[symbol] ?? symbol;
			const times = run.length / symbol.length;
			return times < MANY ? ` ${`${name} `.repeat(times)}` : ` ${name} ${times} times `;
		})
		.replace(/\s+/g, ' ')
		.trim();
}

const OPERATOR = /^\d?[|&;<>]/;

/**
 * Whether the space before `words[at]` must be heard: else `/ tmp` sounds like
 * `/tmp`, and `build /` like `build/`. It is clear after a command or a flag.
 */
function needsSpace(words: string[], at: number): boolean {
	const [before = '', word] = [words[at - 1], words[at]];
	if (at === 0 || OPERATOR.test(before) || OPERATOR.test(word)) return false;
	if (/[/*~]$|(?:^|\/)\.{1,2}$/.test(before)) return true;
	if (at === 1 || before.startsWith('-') || OPERATOR.test(words[at - 2])) return false;
	return /^[/.*~]/.test(word);
}

/** Code, a command, a path or a web address: every symbol as a word. */
export function spellOut(code: string): string {
	return code
		.trim()
		.split(/\s+/)
		.map((word, at, words) => (needsSpace(words, at) ? 'space ' : '') + symbolsAloud(word))
		.join(' ');
}

/** A word that sounds as it is written. */
const PLAIN = /^["“(]?[\p{L}\p{M}\p{N}]+(?:['’][\p{L}\p{M}]+)*[.,;:!?]?["”)]?$/u;

/** Each line of a value that must be heard as it is: only a sentence of plain words isn't spelled out. */
export function exactLines(text: string): string[] {
	const aloud = (line: string) => {
		const words = line.trim().split(/\s+/);
		return words.length > 1 && words.every((w) => PLAIN.test(w)) ? words.join(' ') : spellOut(line);
	};
	return text.split('\n').map(aloud).filter(Boolean);
}

/** A word that is code and not prose: an address, a path, a flag, a name with symbols in it. */
const CODE = [
	/[\\|<>=~^{}&$]\p{L}|\p{L}[\\|<>=~^{}&$]|[/\\|<>=~^{}&]{2}/u,
	/^[\\|<>=~^{}&*/$]+$/,
	/\*[./\\]|[./\\]\*|^\.\p{L}/u,
	/^--?\p{L}/u,
	/[\p{L}\p{N}][/_@][\p{L}\p{N}]/u,
	/^[/~.]+\/|\/$/,
	/[\p{L}_]\.\p{L}{2,}/u
];
const isCode = (word: string): boolean => CODE.some((sign) => sign.test(word));

/** A word, apart from the punctuation before and after it. */
const WORD = /^(["'“‘([]*)(.*?)([.,;:!?"'”’)\]]*)$/su;

/** A word that is bold, italic or struck out. */
const MARKED = /^(\*{1,3}|_{1,3}|~~)(\S*[\p{L}\p{N}]\S*)\1$/u;

/** The marks at one end of bold text of several words. */
const HALF_MARKED = /^(?:\*+|_+|~~)(?=[\p{L}\p{N}])|(?<=[\p{L}\p{N}.,:!?])(?:\*+|_+|~~)$/gu;

/** `word` without the marks that only change how it looks. In a name such as `_config.yml` they are more. */
function unmarked(word: string): string {
	const marked = MARKED.exec(word);
	if (marked) return marked[2];
	const half = word.replace(HALF_MARKED, '');
	return isCode(half) ? word : half;
}

function wordAloud(word: string): string {
	if (/^\.{1,2}$/.test(word)) return spellOut(word);
	const [, before, bare, after] = WORD.exec(word) ?? ['', '', word, ''];
	const plain = unmarked(bare);
	return `${before}${isCode(plain) ? spellOut(plain) : plain}${after}`;
}

/** Prose: only the words in it that are code are spelled out. */
export function proseAloud(text: string): string {
	return text
		.replace(/`+([^`\n]+)`+/g, (_, code: string) => spellOut(code))
		.split(/\s+/)
		.map(wordAloud)
		.join(' ')
		.trim();
}

/** Something in it can be heard. */
const HEARD = /[\p{L}\p{N}]/u;

/** Each line of code that has something in it. */
export function codeLines(code: string): string[] {
	return code.split('\n').map(spellOut).filter(Boolean);
}

/** Each line of a text, which may be Markdown. Code in it is spelled out. */
export function proseLines(text: string): string[] {
	const lines: string[] = [];
	let code = false;
	for (const line of text.split('\n')) {
		const fence = /^\s*(?:`{3,}|~{3,})(.*)$/.exec(line);
		if (fence) {
			code = !code;
			lines.push(spellOut(fence[1]));
		} else if (code) lines.push(spellOut(line));
		else lines.push(proseAloud(line.replace(/^\s*(?:#{1,6}|>|[-*+])\s+/, '')));
	}
	return lines.filter((line) => HEARD.test(line));
}
