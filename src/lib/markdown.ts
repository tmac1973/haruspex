import { isWebClient } from '#lib/buildFlags.ts';
import { Marked } from 'marked';
import hljs from 'highlight.js/lib/core';
import { classifyShellRisk } from '#lib/shell/riskyCommands.ts';
import { sanitizeHtml } from '#lib/sanitize.ts';
import { audioFigureHtml } from '#lib/audio/figure.ts';
import type { CodePathLinker, PathRef } from '#lib/code/paths.ts';

// Register only the languages we need to keep the bundle small
import javascript from 'highlight.js/lib/languages/javascript';
import typescript from 'highlight.js/lib/languages/typescript';
import python from 'highlight.js/lib/languages/python';
import bash from 'highlight.js/lib/languages/bash';
import json from 'highlight.js/lib/languages/json';
import css from 'highlight.js/lib/languages/css';
import xml from 'highlight.js/lib/languages/xml';
import rust from 'highlight.js/lib/languages/rust';
import sql from 'highlight.js/lib/languages/sql';
import yaml from 'highlight.js/lib/languages/yaml';
import powershell from 'highlight.js/lib/languages/powershell';
import { escapeHtml } from '#lib/utils/escapeHtml.ts';

hljs.registerLanguage('javascript', javascript);
hljs.registerLanguage('js', javascript);
hljs.registerLanguage('typescript', typescript);
hljs.registerLanguage('ts', typescript);
hljs.registerLanguage('python', python);
hljs.registerLanguage('bash', bash);
hljs.registerLanguage('sh', bash);
hljs.registerLanguage('shell', bash);
hljs.registerLanguage('zsh', bash);
// No fish grammar ships with highlight.js; bash's colours its commands,
// strings and variables well enough.
hljs.registerLanguage('fish', bash);
hljs.registerLanguage('json', json);
hljs.registerLanguage('css', css);
hljs.registerLanguage('html', xml);
hljs.registerLanguage('xml', xml);
hljs.registerLanguage('rust', rust);
hljs.registerLanguage('sql', sql);
hljs.registerLanguage('yaml', yaml);
hljs.registerLanguage('yml', yaml);
hljs.registerLanguage('powershell', powershell);
hljs.registerLanguage('ps1', powershell);
hljs.registerLanguage('pwsh', powershell);

// Code-block languages that get a Run/Paste card in the Shell tab: whatever
// shell the session runs, since the model labels a block after it (`fish` in
// a fish session) as often as it follows the prompt's `bash`. PowerShell
// (Windows) joins the bash family here so its suggestions are runnable too.
const SHELL_LANGS = new Set(['bash', 'sh', 'shell', 'zsh', 'fish', 'powershell', 'ps1', 'pwsh']);

// Languages whose multi-line blocks we split into one card per command. The
// splitter's heuristics (heredocs, continuations, control flow) are bash-aware,
// with fish's block words added to SHELL_CONTROL_RE, so PowerShell blocks are
// left intact as a single card.
const SPLITTABLE_SHELL_LANGS = new Set(['bash', 'sh', 'shell', 'zsh', 'fish']);

function renderShellHeaderExtras(text: string): string {
	const risk = classifyShellRisk(text);
	const chips = risk.matched
		? risk.reasons
				.map(
					(r) =>
						`<span class="risky-chip" title="${escapeHtml(r.description)}">${escapeHtml(r.label)}</span>`
				)
				.join('')
		: '';
	// data-action clicks are routed by markdownActions.ts to a CustomEvent
	// the Shell tab listens for. Outside the Shell tab the .paste-btn /
	// .run-btn are hidden via the body:not(.shell-tab-active) CSS rule, so
	// this is dead UI in chat or jobs context.
	const pasteBtn = `<button class="paste-btn" data-action="shell-paste" title="Type the command at the shell prompt — does NOT press Enter">Paste</button>`;
	const runBtn = `<button class="run-btn" data-action="shell-run" title="Paste, press Enter, then send the command's output back to the assistant for analysis">Run</button>`;
	return `${chips}${pasteBtn}${runBtn}`;
}

function renderCodeBlock(text: string, lang: string | undefined, showLangLabel: boolean): string {
	const language = lang && hljs.getLanguage(lang) ? lang : undefined;
	const highlighted = language ? hljs.highlight(text, { language }).value : escapeHtml(text);

	const langLabel =
		showLangLabel && lang ? `<span class="code-lang">${escapeHtml(lang)}</span>` : '';
	const shellExtras = lang && SHELL_LANGS.has(lang) ? renderShellHeaderExtras(text) : '';

	return `<div class="code-block">
		<div class="code-header">
			${langLabel}
			<div class="code-actions">
				${shellExtras}
				<button class="copy-btn" data-action="copy">Copy</button>
			</div>
		</div>
		<pre><code class="${language ? `hljs language-${language}` : ''}">${highlighted}</code></pre>
	</div>`;
}

/**
 * The Code transcript's path links: set for the length of one synchronous
 * `renderMarkdown` call that asked for them, null otherwise, so every other
 * caller (Chat, the Shell sidebar) renders exactly as before.
 */
let activeLinker: CodePathLinker | null = null;

/** Where a plain-text path may start: not inside a URL, a word or another path. */
const PATH_START =
	/(?<![\w/.:@~%#?=&-])(?:\.{1,2}\/|\/)?[\w@+-][\w@.+-]*(?:\/[\w@.+-]+)*(?::\d+(?::\d+)?)?/g;
/** The same, anchored, with the sentence punctuation after it left out. */
const PATH_AT = /^(?:\.{1,2}\/|\/)?[\w@+-][\w@.+-]*(?:\/[\w@.+-]+)*(?::\d+(?::\d+)?)?/;

/** A path reference, minus a trailing full stop, that `linker` accepts. */
function linkedRef(raw: string, linker: CodePathLinker): { raw: string; ref: PathRef } | null {
	const trimmed = raw.replace(/\.+$/, '');
	const ref = linker(trimmed);
	return ref ? { raw: trimmed, ref } : null;
}

/** A button the Code transcript turns into "open in the editor". */
function pathButton(ref: PathRef, inner: string): string {
	const line = ref.line ? ` data-line="${ref.line}"` : '';
	const title = `Open ${ref.path}`;
	const open = `<button type="button" class="code-path" data-action="code-path" data-path="${escapeHtml(ref.path)}"${line} title="${escapeHtml(title)}">${inner}</button>`;
	if (!ref.preview) return open;
	return `${open} <button type="button" class="code-preview" data-action="code-preview" data-path="${escapeHtml(ref.path)}" title="Open in the preview window">Preview</button>`;
}

/**
 * The page a click on a Preview button beside a path names; null for a
 * click anywhere else. Takes the click when it was on one.
 */
export function codePreviewFromClick(event: MouseEvent): string | null {
	const btn = (event.target as HTMLElement | null)?.closest<HTMLElement>(
		'button[data-action="code-preview"]'
	);
	const path = btn?.dataset.path;
	if (!path) return null;
	event.preventDefault();
	return path;
}

/**
 * The path a click on a `pathButton` names, and its line when it has one;
 * null for a click anywhere else. Takes the click (`preventDefault`) when it
 * was on one. For a transcript's delegated `onclick`.
 */
export function codePathFromClick(event: MouseEvent): { path: string; line: number | null } | null {
	const btn = (event.target as HTMLElement | null)?.closest<HTMLElement>(
		'button[data-action="code-path"]'
	);
	const path = btn?.dataset.path;
	if (!path) return null;
	event.preventDefault();
	const line = Number(btn.dataset.line);
	return { path, line: Number.isFinite(line) && line > 0 ? line : null };
}

const marked = new Marked({
	extensions: [
		{
			name: 'codePath',
			level: 'inline',
			start(src: string) {
				const linker = activeLinker;
				if (!linker) return undefined;
				for (const m of src.matchAll(PATH_START)) {
					if (linkedRef(m[0], linker)) return m.index;
				}
				return undefined;
			},
			tokenizer(src: string) {
				const linker = activeLinker;
				if (!linker) return undefined;
				const m = PATH_AT.exec(src);
				if (!m) return undefined;
				const hit = linkedRef(m[0], linker);
				// A word-ish character right after it means we stopped mid-word.
				if (!hit || /^[\w/@~-]/.test(src.slice(hit.raw.length))) return undefined;
				return { type: 'codePath', raw: hit.raw, ref: hit.ref };
			},
			renderer(token) {
				return pathButton(token.ref as PathRef, escapeHtml(token.raw));
			}
		}
	],
	renderer: {
		/**
		 * `[bear](assets/bear/bear.glb)` names a file in the folder just as
		 * `assets/bear/bear.glb` does, so it opens in the editor too. Left as a
		 * link, a click sent the app's router to a page that doesn't exist.
		 */
		link(token) {
			// `notebook:<id>` and `notebook:<id>#<card>`: open it in the
			// Notebooks tab (markdownActions' `notebook-open`).
			const nb = notebookLink(token.href);
			if (nb) {
				const card = nb.card ? ` data-card="${escapeHtml(nb.card)}"` : '';
				return `<button type="button" class="notebook-link" data-action="notebook-open" data-notebook="${escapeHtml(nb.id)}"${card} title="Open the notebook">${this.parser.parseInline(token.tokens)}</button>`;
			}
			const linker = activeLinker;
			if (!linker || /^[a-z][a-z0-9+.-]*:|^#/i.test(token.href)) return false;
			// A bare `stats.js` in prose may be a word, but as a link target it
			// can only be a file, so it gets the `./` that makes it a path.
			const href = token.href.includes('/') ? token.href : `./${token.href}`;
			const ref = linker(href);
			if (!ref) return false;
			// The text renders unlinked, so a path in it doesn't nest a button.
			activeLinker = null;
			try {
				return pathButton(ref, this.parser.parseInline(token.tokens));
			} finally {
				activeLinker = linker;
			}
		},
		codespan({ text }: { text: string }) {
			const ref = activeLinker?.(text) ?? null;
			return ref ? pathButton(ref, `<code>${escapeHtml(text)}</code>`) : false;
		},
		code({ text, lang: rawLang }: { text: string; lang?: string }) {
			const lang = rawLang?.toLowerCase();
			// A shell block that's just a list of independent one-line commands
			// gets split into one code-block per command, so each command gets
			// its own Run/Paste button and its own risk classification. This
			// stops a single Run from firing a whole batch (e.g. a `reboot`
			// bundled in with harmless commands). Anything with control flow,
			// continuations, heredocs or unterminated quotes is left intact.
			if (lang && SPLITTABLE_SHELL_LANGS.has(lang)) {
				const commands = splitShellCommands(text);
				if (commands) {
					return `<div class="cmd-list">${commands
						.map((cmd) => renderCodeBlock(cmd, lang, false))
						.join('')}</div>`;
				}
			}
			return renderCodeBlock(text, lang, true);
		}
	}
});

// Shell keywords / line shapes that mean the block is more than a flat list
// of independent commands — splitting it per line would break the construct.
// The second group is fish's: its blocks close with `end`, and a line that
// starts with `and` / `or` runs on the previous line's status.
const SHELL_CONTROL_RE =
	/^(for|while|until|if|then|else|elif|fi|do|done|case|esac|function|select|in|begin|switch|end|and|or)\b/;

/**
 * Does this line end while still inside an open single/double quote? That
 * signals a multi-line quoted string, so the block can't be split safely.
 * Walks the line respecting backslash escapes (in double quotes and
 * unquoted text) and stops at an unquoted `#` comment.
 */
function lineEndsInsideQuote(line: string): boolean {
	let quote: string | null = null;
	for (let i = 0; i < line.length; i++) {
		const c = line[i];
		if (quote) {
			if (c === '\\' && quote === '"') {
				i++;
				continue;
			}
			if (c === quote) quote = null;
		} else {
			if (c === '#') break;
			if (c === '\\') {
				i++;
				continue;
			}
			if (c === '"' || c === "'") quote = c;
		}
	}
	return quote !== null;
}

/**
 * Does this trimmed line look like part of a multi-line shell construct,
 * rather than a self-contained command? Any of these means the block can't
 * be split per line: a `\` / `&&` / `||` / `|` continuation, a heredoc, a
 * control-flow keyword, a `{`/`(` group opener (or `}`/`)` closer), or an
 * unterminated quote.
 */
function isMultiLineConstructLine(t: string): boolean {
	if (/(\\|&&|\|\||\|)$/.test(t)) return true; // line continuation
	if (/<<-?\s*['"]?[A-Za-z_]/.test(t)) return true; // heredoc
	if (SHELL_CONTROL_RE.test(t)) return true;
	if (/\b(then|do)$/.test(t)) return true;
	if (/[{(]$/.test(t) || t === '}' || t === ')') return true; // block/group
	return lineEndsInsideQuote(t);
}

/**
 * Split a shell code block into one segment per independent command, or
 * return null if it isn't a flat list of simple commands (in which case the
 * caller renders it as a single block, unchanged).
 *
 * Each returned segment keeps the comment lines that immediately preceded
 * its command, so the model's explanatory `# ...` notes stay attached to
 * the command they describe. Returns null when there's only one command —
 * there's nothing to split — or when any line looks like it's part of a
 * multi-line construct (see isMultiLineConstructLine).
 */
export function splitShellCommands(text: string): string[] | null {
	const lines = text.replace(/\r\n?/g, '\n').replace(/\n+$/, '').split('\n');

	for (const line of lines) {
		const t = line.trim();
		if (t === '' || t.startsWith('#')) continue;
		if (isMultiLineConstructLine(t)) return null;
	}

	const segments: string[] = [];
	let pendingComments: string[] = [];
	for (const line of lines) {
		const t = line.trim();
		if (t === '') continue;
		if (t.startsWith('#')) {
			pendingComments.push(line);
			continue;
		}
		segments.push([...pendingComments, line].join('\n'));
		pendingComments = [];
	}
	// Trailing comments with no following command: attach to the last segment
	// so they aren't dropped (and so a comment-only block isn't "split").
	if (pendingComments.length) {
		if (segments.length === 0) return null;
		segments[segments.length - 1] += '\n' + pendingComments.join('\n');
	}

	return segments.length > 1 ? segments : null;
}

/**
 * Local models occasionally emit GFM tables with a malformed separator row —
 * e.g. `| :--- | :--- | :--- | :--- :--- |` (4 cells for a 5-column header,
 * because two `:---` tokens got crammed into one cell with a missing pipe).
 * Marked is strict about table structure and falls back to rendering the
 * whole block as plain text when this happens. This preprocessor detects
 * that case and rewrites the separator row to match the header column count.
 */
function fixMalformedTables(text: string): string {
	const lines = text.split('\n');
	for (let i = 0; i < lines.length - 1; i++) {
		const header = lines[i].trim();
		const sep = lines[i + 1].trim();

		// Header must be pipe-delimited on both sides with ≥2 columns
		if (!header.startsWith('|') || !header.endsWith('|')) continue;
		const headerCells = header.slice(1, -1).split('|').length;
		if (headerCells < 2) continue;

		// Candidate separator: only `:`, `-`, `|`, whitespace — and contains a dash
		if (!/^[\s|:-]+$/.test(sep) || !/-/.test(sep)) continue;

		// Strict separator shape that marked would accept
		const wellFormed = /^\|\s*:?-{2,}:?\s*(?:\|\s*:?-{2,}:?\s*)*\|$/.test(sep);

		// Extract the alignment tokens present (to decide the rebuilt shape)
		const alignTokens = sep.match(/:?-{2,}:?/g) || [];

		if (wellFormed && alignTokens.length === headerCells) continue;

		// Rebuild: use the first alignment seen, or default to left-aligned
		const align = alignTokens[0] || ':---';
		lines[i + 1] = '| ' + Array(headerCells).fill(align).join(' | ') + ' |';
	}
	return lines.join('\n');
}

/**
 * Remove `<tool_call>` XML artifacts from model chat content.
 *
 * Local models (especially Qwen 9B after a long tool-calling chain)
 * sometimes emit a tool call as raw text content instead of through the
 * structured `tool_calls` field in the API response. When the JSON
 * inside is malformed or truncated, the agent loop's parser swallows
 * the error and the text ends up in the final synthesis, polluting the
 * rendered output and the saved conversation history.
 *
 * This helper strips three shapes in order:
 *   1. Complete `<tool_call>...</tool_call>` blocks
 *   2. Stray closing `</tool_call>` tags with no matching opener
 *   3. Stray opening `<tool_call>` tags with no matching closer
 *
 * Used at both commit time (onComplete in the chat store) and render
 * time (via renderMarkdown) so the artifacts never reach the DOM and
 * never get sent back to the model as history on the next turn.
 */
/**
 * Remove `<think>…</think>` reasoning blocks from model output.
 *
 * Both replacements are needed: `appendStreamDelta` closes the block once
 * real content arrives, but a turn that only ever reasons leaves it open at
 * the end of the buffer.
 *
 * Used by `finalizeStreamText` so `finalText` carries visible text only —
 * callers that pattern-match on it (e.g. the guided-planning verifier's
 * "PLAN OK") would otherwise never match for a reasoning model. Callers that
 * want the reasoning back (the shell tab's collapsible UI) use `rawText`.
 */
export function stripThinkBlocks(text: string | null | undefined): string {
	return (text ?? '')
		.replace(/<think>[\s\S]*?<\/think>/g, '') // closed reasoning blocks
		.replace(/<think>[\s\S]*$/, ''); // a still-open block at the end
}

const THINK_OPEN = '<think>';
const THINK_CLOSE = '</think>';

/**
 * Split model output into its reasoning and answer halves.
 *
 * The inverse-and-complement of `stripThinkBlocks`: `answer` is what that
 * function returns, and `reasoning` is everything it throws away. One pass so
 * the two can't disagree about where a block ends.
 *
 * Works on every path the app has, because both converge on the same shape:
 * the streaming folder (`appendStreamDelta`) wraps reasoning-channel deltas in
 * `<think>` tags, the non-streaming path's `combineReasoningAndContent` does
 * the same to a whole response, and a server that emits literal `<think>` tags
 * inline in its content (llama.cpp without `--reasoning-format`, which is the
 * common case) needs no conversion at all.
 *
 * An unterminated trailing `<think>` counts as reasoning rather than being
 * discarded: mid-stream that is the live case, and at the end of a turn it is
 * a model that reasoned its way to EOS.
 */
export function splitThinkChannels(text: string | null | undefined): {
	reasoning: string;
	answer: string;
} {
	if (!text) return { reasoning: '', answer: '' };
	let reasoning = '';
	let answer = '';
	let i = 0;
	while (i < text.length) {
		const open = text.indexOf(THINK_OPEN, i);
		if (open === -1) {
			answer += text.slice(i);
			break;
		}
		answer += text.slice(i, open);
		const bodyStart = open + THINK_OPEN.length;
		const close = text.indexOf(THINK_CLOSE, bodyStart);
		// Blocks from separate model calls read as separate paragraphs.
		if (reasoning) reasoning += '\n\n';
		if (close === -1) {
			// Unclosed: everything after the tag is reasoning so far.
			reasoning += text.slice(bodyStart);
			break;
		}
		reasoning += text.slice(bodyStart, close);
		i = close + THINK_CLOSE.length;
	}
	return { reasoning, answer };
}

/** The reasoning half alone — see `splitThinkChannels`. */
export function extractThinkBlocks(text: string | null | undefined): string {
	return splitThinkChannels(text).reasoning;
}

export function stripToolCallArtifacts(text: string): string {
	let out = text.replace(/<tool_call>[\s\S]*?<\/tool_call>/g, '');
	out = out.replace(/<\/tool_call>/g, '');
	out = out.replace(/<tool_call>/g, '');
	// Also strip <function=name>...<parameter=...>... blocks that
	// some remote inference servers emit instead of native tool_calls
	// JSON. Matches the `extractFunctionStyleToolCalls` grammar in
	// parser.ts: a function block runs from <function=...> until the
	// next <function=...>, a </function>, or end of string.
	out = out.replace(/<function=[a-zA-Z_][\w]*\s*>[\s\S]*?(?:<\/function>|(?=<function=)|$)/g, '');
	return out;
}

/**
 * Render-time content sanitizer. On top of `stripToolCallArtifacts`,
 * hides any trailing unclosed HTML-like tag (e.g. `</`, `</t`, `<div`)
 * at the end of the input.
 *
 * This addresses a specific streaming UX bug: when the model emits a
 * `</tool_call>` tag character-by-character, marked's HTML parser sees
 * a growing partial tag (`</` → `</t` → `</to` → …) and flickers it
 * in and out of the DOM as each chunk arrives. Stripping the trailing
 * partial tag until a closing `>` arrives keeps the stream visually
 * stable. Legitimate HTML in the middle of the content is untouched;
 * only a tag at the very end without its closing `>` gets hidden.
 */
function sanitizeForRender(text: string, resolved?: ResolvedImages): string {
	let out = stripToolCallArtifacts(text);
	// Matches `<`, `</`, `<tag`, `</tag`, etc. at the very end of the
	// string. Requires at least a `<` and no `>` after it. The tag-name
	// character class excludes space so plain text like `5 < 10` isn't
	// matched.
	out = out.replace(/<\/?[a-zA-Z0-9_-]*$/, '');
	// Every markdown image ref resolves to exactly one of four outcomes:
	//
	//   1. A cached image → a <figure> served from haruspex-img://, with an
	//      attribution caption built from stored provenance.
	//   2. Cached audio (haruspex-audio://) → a <figure> with a native player.
	//   3. A data: URL → left alone. The Python sandbox writes these for
	//      inline plots and they are already local.
	//   4. Anything else → dropped entirely.
	//
	// Case 4 covers three situations with one behaviour, deliberately: a
	// relative path the model invented (`![plot](sine_wave.png)`), an image
	// still being fetched, and an image whose fetch failed or was never
	// eligible. All render as nothing, so a failure is indistinguishable from
	// a slow load and neither produces a broken-image icon.
	//
	// It also means a bare remote http(s) URL is no longer passed through,
	// which is what guarantees no image request ever originates in the
	// webview. The CSP enforces the same thing a second time.
	out = out.replace(/!\[([^\]]*)\]\(([^)]+)\)/g, (match, alt, src) => {
		const trimmed = String(src).trim();
		if (/^data:/i.test(trimmed)) return match;
		const audio = audioFigureHtml(trimmed, String(alt));
		if (audio) return audio;
		const figure = resolved?.figureFor(trimmed, String(alt));
		return figure ?? '';
	});
	// The model is told to write a song as an image, but sometimes writes it
	// as a plain link (`[Listen to Rain](haruspex-audio://…)`). The webview
	// can't follow that scheme, so the link would do nothing: give it the
	// player instead. Other links are left alone.
	out = out.replace(/\[([^\]]*)\]\(([^)\s]+)\)/g, (match, text, href) => {
		return audioFigureHtml(String(href), String(text)) ?? match;
	});
	return out;
}

function convertThinkingBlocks(text: string): string {
	// If a message consists entirely of <think>...</think> with nothing
	// after the closing tag (Qwen sometimes wraps its whole answer in
	// thinking and emits EOS immediately), the thinking content IS the
	// answer — promote it out of the block and render it as plain prose
	// so the user doesn't see an empty assistant message.
	const stripped = text.replace(/<think>[\s\S]*?<\/think>/g, '').trim();
	const thinkingOnly = stripped.length === 0;
	return text.replace(/<think>([\s\S]*?)<\/think>/g, (_match, content: string) => {
		const trimmed = content.trim();
		if (!trimmed) return '';
		if (thinkingOnly) return `${trimmed}\n\n`;
		return `<details class="thinking-block"><summary>Thinking...</summary>\n\n${trimmed}\n\n</details>\n\n`;
	});
}

function convertTableToColumnFirst(tableHtml: string): string {
	// Parse table into a 2D grid
	const rows: string[][] = [];
	const rowMatches = tableHtml.match(/<tr[\s\S]*?<\/tr>/gi) || [];

	for (const rowHtml of rowMatches) {
		const cells: string[] = [];
		const cellMatches = rowHtml.match(/<(?:td|th)[^>]*>([\s\S]*?)<\/(?:td|th)>/gi) || [];
		for (const cellHtml of cellMatches) {
			const text = cellHtml.replace(/<[^>]+>/g, '').trim();
			cells.push(text);
		}
		if (cells.length > 0) {
			rows.push(cells);
		}
	}

	if (rows.length < 2 || rows[0].length < 2) {
		// Too small to reorder — just flatten
		return rows.map((r) => r.join(', ')).join('. ');
	}

	const headers = rows[0]; // Column headers
	const dataRows = rows.slice(1);
	const numCols = headers.length;
	const parts: string[] = [];

	// Read column by column (skipping column 0 which is the row label)
	for (let col = 1; col < numCols; col++) {
		parts.push(`${headers[col]}.`);
		for (const row of dataRows) {
			const label = row[0] || '';
			const value = row[col] || '';
			if (label && value) {
				parts.push(`${label}: ${value}.`);
			}
		}
	}

	return parts.join(' ');
}

export function stripMarkdownForTTS(text: string, readTablesByColumn = true): string {
	const html = marked.parse(fixMalformedTables(convertThinkingBlocks(text))) as string;

	// Remove thinking blocks
	let cleaned = html.replace(/<details[\s\S]*?<\/details>/g, '');
	// Remove code blocks entirely
	cleaned = cleaned.replace(/<div class="code-block">[\s\S]*?<\/div>\s*<\/div>/g, '');
	cleaned = cleaned.replace(/<pre[\s\S]*?<\/pre>/g, '');

	// Convert tables to column-first reading order
	if (readTablesByColumn) {
		cleaned = cleaned.replace(/<table[\s\S]*?<\/table>/gi, (tableHtml) => {
			return ' ' + convertTableToColumnFirst(tableHtml) + ' ';
		});
	}

	// Convert block elements to pauses before stripping tags
	cleaned = cleaned.replace(/<\/h[1-6]>/g, '.\n\n');
	cleaned = cleaned.replace(/<\/p>/g, '.\n');
	cleaned = cleaned.replace(/<\/li>/g, '.\n');
	cleaned = cleaned.replace(/<\/tr>/g, '.\n');
	cleaned = cleaned.replace(/<br\s*\/?>/g, '.\n');
	// Remove all HTML tags, keeping text content
	cleaned = cleaned.replace(/<[^>]+>/g, ' ');
	// Decode HTML entities
	cleaned = cleaned.replace(/&amp;/g, '&');
	cleaned = cleaned.replace(/&lt;/g, '<');
	cleaned = cleaned.replace(/&gt;/g, '>');
	cleaned = cleaned.replace(/&quot;/g, '"');
	cleaned = cleaned.replace(/&#39;/g, "'");
	cleaned = cleaned.replace(/&nbsp;/g, ' ');
	// Remove URLs
	cleaned = cleaned.replace(/https?:\/\/\S+/g, '');
	// Clean up double periods
	cleaned = cleaned.replace(/\.{2,}/g, '.');
	cleaned = cleaned.replace(/\.\s*\./g, '.');
	// Remove emojis
	cleaned = cleaned.replace(/\p{Emoji_Presentation}/gu, '');
	cleaned = cleaned.replace(/\p{Extended_Pictographic}/gu, '');
	// Collapse whitespace
	cleaned = cleaned.replace(/\s+/g, ' ');
	return cleaned.trim();
}

/**
 * Rewrite inline citations the model emitted as markdown links into
 * numbered references, and return the ordered list of cited URLs.
 *
 * The model is prompted to cite facts with a markdown link pointing at
 * a URL it fetched this turn: `...16 GB of RAM [source](https://example.com)`.
 * Using the real URL as the citation target — instead of asking the
 * model to track a `[N]` → source mapping in its head — removes the
 * main failure mode small local models hit: inventing out-of-range
 * numbers when they want to look authoritative.
 *
 * A link counts as a citation when *either* is true:
 *   - its URL appears in `fetchedUrls` (the model read that page), or
 *   - its anchor text reads as a citation marker (the literal word
 *     "source" / "ref" / "cite", or a bare/bracketed number).
 *
 * The anchor-text rule keeps citations the model emitted for URLs it
 * only saw in search snippets — those links are still useful, so we'd
 * rather include them than silently drop them. Every citation is
 * numbered sequentially in first-appearance order and added to
 * `citedUrls`; the chip row below the reply renders the same list in
 * the same order, so clicking `[3]` opens the third chip.
 *
 * Only citation-marker anchors are rewritten to `[N]`. A prose anchor
 * (e.g. `[Wikipedia](...)`) keeps its text; when its URL was fetched it
 * still gets a slot in `citedUrls`, otherwise it is an ordinary outbound
 * hyperlink.
 *
 * Idempotent: running the same text through twice yields the same
 * output, because `[\[N\]](url)` still reads as a citation anchor and
 * re-maps to the same slot.
 */
export interface ProcessedCitations {
	content: string;
	citedUrls: string[];
}

// Matches `[anchor](url)` where the anchor may contain escape sequences
// like `\[` / `\]` (so already-numbered citations with `[\[1\]]` anchors
// round-trip cleanly on a second pass) and the URL contains no whitespace
// or closing paren. Does not support escaped parens in URLs — unusual in
// practice, and marked's own parser has the same limitation.
const MARKDOWN_LINK_RE = /\[((?:\\.|[^\]])*)\]\(([^)\s]+)\)/g;

// Permissive variant that also matches URLs containing whitespace or
// other non-URL characters — used only for the cleanup pass below,
// where we look for citation-style links whose URL is a malformed
// breadcrumb rather than a real URL. Captures one optional leading
// space so stripping consumes the gap before the citation marker.
const MALFORMED_CITATION_RE = /( )?\[((?:\\.|[^\]])*)\]\(([^)]+)\)/g;

// Characters that should never appear inside a real URL but reliably
// appear in search-result breadcrumb display paths — the form some
// engines render as `https://site.com › section › page…`. When a
// citation's "URL" contains any of these, the model almost certainly
// copied the snippet's display line rather than the real href.
const BREADCRUMB_URL_SIGNAL_RE = /[\s›…]|\.\.\./;

// Anchor-text patterns that signal "this is a citation" rather than
// "this is prose with a hyperlink". Matches the literal word "source" /
// "src" / "ref" / "cite" / "citation", a bare number, or a bracketed /
// escaped-bracketed number. Case-insensitive and whitespace-tolerant.
const CITATION_ANCHOR_RE =
	/^\s*(?:source|src|ref|refs|cite|citation|citations|\d+|\\?\[\d+\\?\])\s*$/i;

// Heading line that introduces a bibliography / reference section.
// Matches common markdown forms: `## Sources`, `**References**`,
// `Sources:`, a plain `Sources` line, etc.
const SOURCES_HEADING_RE =
	/^(?:#{1,6}\s+)?(?:\*\*\s*)?(?:sources?|references?|bibliography|citations?)(?:\s*\*\*)?:?\s*$/i;

// Standalone `[N]` reference stub — a line containing nothing but a
// bracketed number (optionally preceded by a list marker). Small local
// models emit these as bibliography entries even though no URLs are
// attached; they render as meaningless `[5]` text in the output.
const REFERENCE_STUB_RE = /^\s*(?:[-*]\s+)?\[\d+\]\s*$/;

/**
 * Remove model-authored bibliography stubs from the tail of an answer.
 *
 * Small local models sometimes append a "Sources" or "References"
 * heading followed by lines like `[5]`, `[3]`, `[1]` — a training-data
 * artifact from academic-style writing. Haruspex already renders the
 * real source list as the chip row below the message, so these stubs
 * are at best duplicative and at worst misleading (the brackets have
 * no URLs behind them, so they read as broken references).
 *
 * Stripping is conservative: only standalone `[N]` lines go, and the
 * "Sources" heading is dropped only when it's immediately followed by
 * such stubs (so we never strip a heading that introduces real prose
 * about sources).
 */
function stripReferenceStubs(text: string): string {
	const lines = text.split('\n');
	const out: string[] = [];
	let i = 0;
	while (i < lines.length) {
		const line = lines[i];
		if (REFERENCE_STUB_RE.test(line)) {
			i++;
			continue;
		}
		if (SOURCES_HEADING_RE.test(line)) {
			// Peek past any blank lines to see if the next substantive
			// line is a stub. If so, drop the heading and the blanks.
			let j = i + 1;
			while (j < lines.length && /^\s*$/.test(lines[j])) j++;
			if (j < lines.length && REFERENCE_STUB_RE.test(lines[j])) {
				// Also tidy a trailing blank left in the output so we don't
				// leave a gap where the section used to start.
				while (out.length > 0 && /^\s*$/.test(out[out.length - 1])) out.pop();
				i = j;
				continue;
			}
		}
		out.push(line);
		i++;
	}
	return out.join('\n');
}

// A line holding only one numbered citation link (optionally a list item).
const BARE_CITATION_LINE_RE = /^[ \t]*(?:[-*][ \t]+)?\[\\\[\d+\\\]\]\(([^)\s]+)\)[ \t]*$/gm;

function hostnameOf(url: string): string | null {
	try {
		return new URL(url).hostname.replace(/^www\./, '') || null;
	} catch {
		return null;
	}
}

function isCitationLink(anchor: string, url: string, fetchedUrls: readonly string[]): boolean {
	return fetchedUrls.includes(url) || CITATION_ANCHOR_RE.test(anchor);
}

export function processCitations(text: string, fetchedUrls: readonly string[]): ProcessedCitations {
	if (!text) return { content: text, citedUrls: [] };

	// First pass: walk every link and record the ones that count as
	// citations, in the order their URL first appears. Linear lookup
	// into fetchedUrls is fine — a typical turn fetches well under 20
	// URLs.
	const urlToIndex = new Map<string, number>();
	const citedUrls: string[] = [];
	for (const match of text.matchAll(MARKDOWN_LINK_RE)) {
		const anchor = match[1];
		const url = match[2];
		if (!isCitationLink(anchor, url, fetchedUrls)) continue;
		if (urlToIndex.has(url)) continue;
		urlToIndex.set(url, citedUrls.length + 1);
		citedUrls.push(url);
	}

	// Second pass: rewrite citation-marker links to numbered anchors. The
	// `\[N\]` escaping keeps marked from treating the bracket as a
	// footnote start. A link with prose anchor text keeps it even when its
	// URL was fetched — `[Granite docs](url)` turned into a bare `[2]` loses
	// the only words saying what the link is. Non-citation links pass
	// through unchanged.
	let content =
		citedUrls.length === 0
			? text
			: text.replace(MARKDOWN_LINK_RE, (match, anchor: string, url: string) => {
					const n = urlToIndex.get(url);
					if (n === undefined || !CITATION_ANCHOR_RE.test(anchor)) return match;
					return `[\\[${n}\\]](${url})`;
				});

	// A line that is nothing but a numbered citation — a model-written
	// source list of `[source](url)` entries — gets the site's hostname so
	// it doesn't read as a bare `[2]`.
	content = content.replace(BARE_CITATION_LINE_RE, (line, url: string) => {
		const host = hostnameOf(url);
		return host ? `${line.trimEnd()} ${host}` : line;
	});

	// Third pass: strip citation-anchored links whose URL is clearly a
	// breadcrumb display path, not a real URL. Marked's parser would
	// otherwise render only the prefix up to the first space as a link
	// and leave the rest as trailing plain text — giving the reader a
	// clickable fragment that points nowhere useful. Dropping the whole
	// citation (and its preceding space) keeps the prose readable
	// without pretending the model cited a real page.
	content = content.replace(
		MALFORMED_CITATION_RE,
		(match, leadingSpace: string | undefined, anchor: string, url: string) => {
			if (!BREADCRUMB_URL_SIGNAL_RE.test(url)) return match;
			if (!CITATION_ANCHOR_RE.test(anchor)) return match;
			void leadingSpace; // intentionally consumed
			return '';
		}
	);

	// Fourth pass: remove model-authored "Sources" / "References"
	// sections that contain only `[N]` stub entries. The chip row
	// below the reply is the canonical source list — a second,
	// stubby one inline is noise.
	content = stripReferenceStubs(content);

	return { content, citedUrls };
}

/**
 * Finalize a streamed assistant reply: strip tool-call artifacts, trim, and
 * resolve citations. Shared by the turn drivers (chat / shell / ephemeral)
 * so the strip→trim→cite pipeline stays identical. Pass the URLs fetched
 * during the turn so citation chips resolve; default `[]` skips citations.
 */
export function finalizeStreamText(
	raw: string,
	fetchedUrls: readonly string[] = []
): ProcessedCitations {
	// Strip reasoning BEFORE tool-call artifacts: a `<tool_call>` emitted inside
	// a reasoning block goes with the block, rather than leaving a stray fragment.
	return processCitations(stripToolCallArtifacts(stripThinkBlocks(raw)).trim(), fetchedUrls);
}

/**
 * Turns a resolved image URL into the HTML that displays it. Supplied by the
 * caller so this module needs no knowledge of the cache, the protocol scheme
 * or the caption rules, and stays a pure synchronous function — which is what
 * lets it keep being called from a `$derived` on every streaming chunk.
 */
export interface ResolvedImages {
	figureFor: (url: string, alt: string) => string | null;
}

/**
 * Each table gets a "Save to notebook" button (markdownActions'
 * `notebook-add-table`), in the desktop app only: the web client has no
 * notebooks of its own to save to. Hidden by CSS where it means nothing (a
 * notebook's own cards, the Notebooks tab switched off).
 */
export function withTableActions(html: string): string {
	if (isWebClient || !html.includes('<table')) return html;
	return html
		.replace(
			/<table>/g,
			'<div class="md-table"><button type="button" class="table-save" data-action="notebook-add-table" title="Save this table to a notebook">📓 Save to notebook</button><table>'
		)
		.replace(/<\/table>/g, '</table></div>');
}

/** The notebook (and card) a `notebook:<id>[#<card>]` link names, or null. */
export function notebookLink(href: string): { id: string; card: string | null } | null {
	const m = /^notebook:([A-Za-z0-9_-]+)(?:#([A-Za-z0-9_-]+))?$/.exec(href.trim());
	return m ? { id: m[1], card: m[2] ?? null } : null;
}

/**
 * `codePaths`: turn file references (`src/app.ts:42`, in backticks or not)
 * that it accepts into "open in the editor" buttons. Only the Code
 * transcript passes it.
 */
export function renderMarkdown(
	text: string,
	resolved?: ResolvedImages,
	codePaths?: CodePathLinker
): string {
	const sanitized = sanitizeForRender(text, resolved);
	const withThinking = convertThinkingBlocks(sanitized);
	const withFixedTables = fixMalformedTables(withThinking);
	// marked passes raw HTML in the source text through verbatim, and this
	// output lands in the DOM via {@html} — sanitize the final HTML so
	// model-authored markup can't execute in the privileged webview.
	// `breaks`: a single newline is a line break, so a poem or an address
	// keeps its lines rather than running together as one paragraph.
	activeLinker = codePaths ?? null;
	try {
		return withTableActions(
			sanitizeHtml(marked.parse(withFixedTables, { breaks: true }) as string)
		);
	} finally {
		activeLinker = null;
	}
}
