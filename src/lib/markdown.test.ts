import { describe, it, expect } from 'vitest';
import { makeCodePathLinker } from '#lib/code/paths.ts';
import {
	codePathFromClick,
	codePreviewFromClick,
	finalizeStreamText,
	processCitations,
	renderMarkdown,
	splitShellCommands,
	stripMarkdownForTTS,
	stripThinkBlocks,
	splitThinkChannels,
	extractThinkBlocks,
	stripToolCallArtifacts
} from '#lib/markdown.ts';

describe('renderMarkdown', () => {
	it('keeps single line breaks, so a poem keeps its lines', () => {
		const html = renderMarkdown('Mounts unlock hidden drives\nStorage waits for the view');
		expect(html).toMatch(/drives<br\s*\/?>\s*Storage/);
	});

	it('renders paragraphs', () => {
		const result = renderMarkdown('Hello world');
		expect(result).toContain('<p>Hello world</p>');
	});

	it('renders headings', () => {
		const result = renderMarkdown('# Title\n\n## Subtitle');
		expect(result).toContain('<h1>Title</h1>');
		expect(result).toContain('<h2>Subtitle</h2>');
	});

	it('renders unordered lists', () => {
		const result = renderMarkdown('- item 1\n- item 2');
		expect(result).toContain('<li>item 1</li>');
		expect(result).toContain('<li>item 2</li>');
	});

	it('renders ordered lists', () => {
		const result = renderMarkdown('1. first\n2. second');
		expect(result).toContain('<ol>');
		expect(result).toContain('<li>first</li>');
	});

	it('renders inline code', () => {
		const result = renderMarkdown('Use `console.log()` to debug');
		expect(result).toContain('<code>console.log()</code>');
	});

	it('renders code blocks with syntax highlighting', () => {
		const result = renderMarkdown('```javascript\nconst x = 1;\n```');
		expect(result).toContain('code-block');
		expect(result).toContain('Copy');
		expect(result).toContain('javascript');
	});

	it('renders code blocks without language', () => {
		const result = renderMarkdown('```\nplain text\n```');
		expect(result).toContain('code-block');
		expect(result).toContain('plain text');
	});

	it('renders bold and italic', () => {
		const result = renderMarkdown('**bold** and *italic*');
		expect(result).toContain('<strong>bold</strong>');
		expect(result).toContain('<em>italic</em>');
	});

	it('renders links', () => {
		const result = renderMarkdown('[click](https://example.com)');
		expect(result).toContain('<a href="https://example.com"');
		expect(result).toContain('click</a>');
	});

	it('escapes HTML in code blocks', () => {
		const result = renderMarkdown('```\n<script>alert("xss")</script>\n```');
		expect(result).not.toContain('<script>');
		expect(result).toContain('&lt;script&gt;');
	});

	it('converts thinking blocks to collapsed details', () => {
		const result = renderMarkdown(
			'<think>Let me reason about this...</think>\n\nThe answer is 42.'
		);
		expect(result).toContain('thinking-block');
		expect(result).toContain('<summary>');
		expect(result).toContain('Thinking...');
		expect(result).toContain('reason about this');
		expect(result).toContain('The answer is 42');
		// When real content follows the block, leave it collapsed.
		expect(result).not.toMatch(/<details[^>]*\bopen\b/);
	});

	it('removes empty thinking blocks', () => {
		const result = renderMarkdown('<think></think>\n\nJust the answer.');
		expect(result).not.toContain('thinking-block');
		expect(result).toContain('Just the answer');
	});

	it('promotes thinking content to the answer when message is thinking-only', () => {
		// Qwen-3.5-with-reasoning failure mode: model wraps its entire
		// summary in <think>...</think> and emits EOS, leaving an empty
		// visible answer. Lift the content out so the user sees it as
		// the answer without a thinking wrapper at all.
		const result = renderMarkdown('<think>Done. F821 means undefined name.</think>');
		expect(result).not.toContain('thinking-block');
		expect(result).not.toContain('<details');
		expect(result).toContain('F821 means undefined name');
	});

	it('promotes thinking content even when only trailing whitespace follows', () => {
		// Whitespace-only tail still counts as thinking-only.
		const result = renderMarkdown('<think>Reasoning here.</think>\n   \n');
		expect(result).not.toContain('thinking-block');
		expect(result).toContain('Reasoning here');
	});

	it('repairs table separator with missing pipe (crammed cells)', () => {
		// Real failure mode from Qwen 9B: 5-column header but separator row has
		// `| :--- | :--- | :--- | :--- :--- |` — two alignment tokens crammed
		// into one cell with a missing pipe. Marked rejects it as a table.
		const md =
			'| Feature | MSP | MSSP | MDR | XDR |\n' +
			'| :--- | :--- | :--- | :--- :--- |\n' +
			'| Cost | Low | Medium | High | Varies |';
		const result = renderMarkdown(md);
		expect(result).toContain('<table>');
		expect(result).toMatch(/<th[^>]*>Feature<\/th>/);
		expect(result).toMatch(/<th[^>]*>XDR<\/th>/);
		expect(result).toMatch(/<td[^>]*>Varies<\/td>/);
	});

	it('repairs table separator with too few cells', () => {
		// Separator row entirely short (3 cells for a 4-column header)
		const md = '| A | B | C | D |\n| --- | --- | --- |\n| 1 | 2 | 3 | 4 |';
		const result = renderMarkdown(md);
		expect(result).toContain('<table>');
		expect(result).toMatch(/<th[^>]*>D<\/th>/);
		expect(result).toMatch(/<td[^>]*>4<\/td>/);
	});

	it('leaves well-formed tables alone', () => {
		const md = '| A | B |\n| --- | --- |\n| 1 | 2 |';
		const result = renderMarkdown(md);
		expect(result).toContain('<table>');
		expect(result).toMatch(/<th[^>]*>A<\/th>/);
		expect(result).toMatch(/<td[^>]*>1<\/td>/);
	});

	it('stripToolCallArtifacts removes complete tool_call blocks', () => {
		const input = 'before <tool_call>{"name":"x","arguments":{}}</tool_call> after';
		expect(stripToolCallArtifacts(input)).toBe('before  after');
	});

	it('stripToolCallArtifacts removes stray closing tag', () => {
		const input = 'partial response </tool_call> more text';
		expect(stripToolCallArtifacts(input)).toBe('partial response  more text');
	});

	it('stripToolCallArtifacts removes stray opening tag', () => {
		const input = 'text <tool_call> followed by prose';
		expect(stripToolCallArtifacts(input)).toBe('text  followed by prose');
	});

	it('stripToolCallArtifacts leaves normal content untouched', () => {
		const input = 'A paragraph with `inline code` and **bold** text.';
		expect(stripToolCallArtifacts(input)).toBe(input);
	});

	it('stripToolCallArtifacts removes <function=...><parameter=...> blocks', () => {
		// The exact leak pattern seen from a misconfigured remote
		// inference server running Qwen3: tool-call tokens rendered
		// into text content instead of the OpenAI tool_calls array.
		const input =
			'before <function=email_summarize_message>' +
			' <parameter=accountId> abc' +
			' <parameter=messageId> 22893' +
			'</function> after';
		expect(stripToolCallArtifacts(input)).toBe('before  after');
	});

	it('stripToolCallArtifacts strips function block that runs to end of string', () => {
		const input = 'here is my plan <function=web_search> <parameter=query> something';
		expect(stripToolCallArtifacts(input)).toBe('here is my plan ');
	});

	it('renderMarkdown strips tool_call XML from rendered output', () => {
		// The exact degradation pattern: model emits tool_call XML in
		// final synthesis content instead of through tool_calls field.
		const md = 'Here is my answer.\n\n<tool_call>\n{"name": "web_search"}\n</tool_call>';
		const result = renderMarkdown(md);
		expect(result).not.toContain('tool_call');
		expect(result).not.toContain('web_search');
		expect(result).toContain('Here is my answer');
	});

	it('renderMarkdown hides trailing unclosed tag during streaming', () => {
		// Reproduces the "</" flicker bug: during streaming the model
		// emits `</tool_call>` character-by-character, and marked keeps
		// opening/closing a partial tag as each char arrives. Stripping
		// the trailing partial tag until `>` arrives keeps the output
		// visually stable.
		const partial1 = 'streaming content <';
		const partial2 = 'streaming content </';
		const partial3 = 'streaming content </t';
		const partial4 = 'streaming content </tool_call';
		// None of these should contain the partial tag in the output
		expect(renderMarkdown(partial1)).not.toContain('&lt;');
		expect(renderMarkdown(partial2)).not.toContain('&lt;');
		expect(renderMarkdown(partial3)).not.toContain('&lt;t');
		expect(renderMarkdown(partial4)).not.toContain('tool_call');
		// But the legitimate prefix remains
		expect(renderMarkdown(partial1)).toContain('streaming content');
		expect(renderMarkdown(partial4)).toContain('streaming content');
	});

	it('renderMarkdown preserves less-than in plain text', () => {
		// `5 < 10` — the `<` is followed by a space, not a tag-name
		// character, so the trailing-tag regex must not match.
		const result = renderMarkdown('5 < 10');
		// marked escapes the `<` to `&lt;` — the content is still there
		expect(result).toContain('5');
		expect(result).toContain('10');
	});

	it('renderMarkdown preserves complete HTML tags in the middle', () => {
		// A complete tag somewhere in the middle should pass through.
		// We only strip trailing unclosed tags at the very end.
		const md = 'text with <strong>emphasis</strong> and more text';
		const result = renderMarkdown(md);
		expect(result).toContain('emphasis');
		expect(result).toContain('more text');
	});

	it('stripMarkdownForTTS produces clean text', () => {
		const md = '## Title\n\n**Bold text** and *italic*.\n\n- Item one\n- Item two';
		const result = stripMarkdownForTTS(md);
		expect(result).toContain('Title');
		expect(result).toContain('Bold text');
		expect(result).toContain('italic');
		expect(result).not.toContain('**');
		expect(result).not.toContain('##');
		expect(result).not.toContain('<');
	});

	it('stripMarkdownForTTS reads tables by column', () => {
		const md =
			'| Board | Price | Rating |\n|---|---|---|\n| ROG Crosshair | $500 | 9.5 |\n| ASRock Pro | $200 | 8.0 |';
		const result = stripMarkdownForTTS(md, true);
		// Should read Price column first, then Rating column
		// "Price. ROG Crosshair: $500. ASRock Pro: $200. Rating. ROG Crosshair: 9.5. ASRock Pro: 8.0."
		expect(result).toContain('Price');
		expect(result).toContain('ROG Crosshair: $500');
		expect(result).toContain('ASRock Pro: $200');
		// Price section should come before Rating section
		expect(result.indexOf('Price')).toBeLessThan(result.indexOf('Rating'));
	});

	it('stripMarkdownForTTS reads tables by row when disabled', () => {
		const md = '| Board | Price |\n|---|---|\n| ROG | $500 |';
		const result = stripMarkdownForTTS(md, false);
		// Should just read row by row
		expect(result).toContain('ROG');
		expect(result).toContain('$500');
	});

	it('stripMarkdownForTTS removes code blocks', () => {
		const md = 'Before code\n\n```js\nconst x = 1;\n```\n\nAfter code';
		const result = stripMarkdownForTTS(md);
		expect(result).toContain('Before code');
		expect(result).toContain('After code');
		expect(result).not.toContain('const x');
	});
});

describe('renderMarkdown image stripping', () => {
	it('drops image refs whose src is a relative path', () => {
		const html = renderMarkdown('Here it is:\n\n![plot](sine_wave.png)\n\nDone.');
		expect(html).not.toContain('<img');
		expect(html).not.toContain('sine_wave.png');
		expect(html).toContain('Here it is');
		expect(html).toContain('Done.');
	});

	it('drops image refs whose src is an absolute non-http path', () => {
		const html = renderMarkdown('![local](/home/tim/foo.png)');
		expect(html).not.toContain('<img');
	});

	// Behaviour change: http(s) refs used to be passed straight through to an
	// <img src>, which made the webview fetch the host directly and bypass the
	// user's proxy. Now a remote URL renders only if it has been fetched into
	// the cache and is handed back through the resolved-images map; a bare one
	// renders nothing. See renderMarkdown image handling below.
	it('drops a bare http(s) image ref with no resolved cache entry', () => {
		const html = renderMarkdown('![logo](https://example.com/logo.png)');
		expect(html).not.toContain('<img');
		expect(html).not.toContain('https://example.com/logo.png');
	});

	it('keeps image refs with data URIs', () => {
		const html = renderMarkdown('![inline](data:image/png;base64,iVBORw0KGgo=)');
		expect(html).toContain('<img');
		expect(html).toContain('data:image/png;base64');
	});
});

describe('renderMarkdown generated audio', () => {
	const hash = '0123456789abcdef'.repeat(4);

	it('turns cached audio into a player’s place, with its hash and title', () => {
		const html = renderMarkdown(`Here:\n\n![Rain <lo-fi>](haruspex-audio://localhost/${hash})`);
		expect(html).toContain('class="chat-audio"');
		expect(html).toContain(`data-audio-hash="${hash}"`);
		// Inside an attribute, so < and > are harmless and come back as they were.
		// (How they are serialised depends on the HTML parser's version.)
		const host = new DOMParser().parseFromString(html, 'text/html').querySelector('.chat-audio');
		expect((host as HTMLElement | null)?.dataset.audioTitle).toBe('Rain <lo-fi>');
		// No source of its own: the scheme won't play in the webview.
		expect(html).not.toContain('haruspex-audio://');
		expect(html).not.toContain('<img');
	});

	it('reads the Windows form of the URL too', () => {
		const html = renderMarkdown(`![song](http://haruspex-audio.localhost/${hash})`);
		expect(html).toContain(`data-audio-hash="${hash}"`);
	});

	it('turns a plain link to cached audio into a player too', () => {
		// What the model wrote for "Chicago Cold": a link, not an image.
		const html = renderMarkdown(`🎵 [Listen to Chicago Cold](haruspex-audio://localhost/${hash})`);
		const host = new DOMParser().parseFromString(html, 'text/html').querySelector('.chat-audio');
		expect((host as HTMLElement | null)?.dataset.audioHash).toBe(hash);
		expect((host as HTMLElement | null)?.dataset.audioTitle).toBe('Listen to Chicago Cold');
		expect(html).not.toContain('<a');
		expect(html).not.toContain('haruspex-audio://');
	});

	it('leaves other links as links', () => {
		const html = renderMarkdown('[docs](https://example.com/song.mp3)');
		expect(html).toContain('<a');
		expect(html).not.toContain('chat-audio');
	});

	it('drops audio from anywhere else', () => {
		for (const src of [
			'https://example.com/song.mp3',
			'song.mp3',
			'haruspex-audio://localhost/../x'
		]) {
			const html = renderMarkdown(`![song](${src})`);
			expect(html).not.toContain('chat-audio');
			expect(html).not.toContain(src);
		}
	});
});

describe('splitShellCommands', () => {
	it('splits a flat list of independent commands', () => {
		expect(splitShellCommands('sudo apt update\nsudo apt upgrade -y\nreboot')).toEqual([
			'sudo apt update',
			'sudo apt upgrade -y',
			'reboot'
		]);
	});

	it('returns null for a single command (nothing to split)', () => {
		expect(splitShellCommands('ls -la')).toBeNull();
	});

	it('keeps preceding comments attached to their command', () => {
		expect(
			splitShellCommands(
				'# refresh package lists\nsudo apt update\n# then upgrade\nsudo apt upgrade -y'
			)
		).toEqual(['# refresh package lists\nsudo apt update', '# then upgrade\nsudo apt upgrade -y']);
	});

	it('skips blank lines between commands', () => {
		expect(splitShellCommands('echo one\n\necho two')).toEqual(['echo one', 'echo two']);
	});

	it('does not split a && / || / | chain spanning lines', () => {
		expect(splitShellCommands('cd /tmp &&\nrm -rf build')).toBeNull();
		expect(splitShellCommands('cat file |\ngrep foo')).toBeNull();
	});

	it('keeps an inline ; or && chain on one line as a single command', () => {
		expect(splitShellCommands('cd /tmp && rm x\necho done')).toEqual([
			'cd /tmp && rm x',
			'echo done'
		]);
	});

	it('does not split backslash line continuations', () => {
		expect(splitShellCommands('echo hello \\\n  world\nls')).toBeNull();
	});

	it('does not split control-flow constructs', () => {
		expect(splitShellCommands('for f in *.txt; do\n  echo "$f"\ndone')).toBeNull();
		expect(splitShellCommands('if [ -f x ]; then\n  cat x\nfi')).toBeNull();
	});

	it('does not split heredocs', () => {
		expect(splitShellCommands('cat <<EOF\nhello\nEOF\nls')).toBeNull();
	});

	it('does not split when a quoted string spans lines', () => {
		expect(splitShellCommands('echo "line one\nline two"\nls')).toBeNull();
	});

	it('splits commands that contain balanced quotes with an apostrophe', () => {
		expect(splitShellCommands('git commit -m "it\'s done"\ngit push')).toEqual([
			'git commit -m "it\'s done"',
			'git push'
		]);
	});

	it('renders a multi-command shell block as separate code-blocks each with a Run button', () => {
		const html = renderMarkdown('```bash\nsudo apt update\nreboot\n```');
		expect(html).toContain('cmd-list');
		// One run button per command
		expect(html.match(/class="run-btn"/g)?.length).toBe(2);
	});

	it('gives fish and zsh blocks Run/Paste cards, whatever the label case', () => {
		for (const lang of ['fish', 'zsh', 'Bash']) {
			const html = renderMarkdown(`\`\`\`${lang}\nsudo mount /dev/sda1 /mnt\n\`\`\``);
			expect(html).toContain('class="run-btn"');
			expect(html).toContain('class="paste-btn"');
		}
	});

	it('splits a flat fish block but keeps its blocks and and/or chains whole', () => {
		const flat = renderMarkdown('```fish\nfindmnt /home\nsudo du -sh /home\n```');
		expect(flat.match(/class="run-btn"/g)?.length).toBe(2);
		expect(splitShellCommands('for f in *.txt\n  echo $f\nend')).toBeNull();
		expect(splitShellCommands('make\nand make install')).toBeNull();
		expect(splitShellCommands('begin\n  ls\nend')).toBeNull();
	});

	it('gives a PowerShell block a Run/Paste card (single card, no bash splitting)', () => {
		const html = renderMarkdown('```powershell\nGet-Process | Sort-Object CPU\n```');
		expect(html).toContain('class="run-btn"');
		expect(html).toContain('class="paste-btn"');
		// PowerShell isn't run through the bash command splitter.
		expect(html).not.toContain('cmd-list');
	});
});

describe('processCitations', () => {
	const fetched = ['https://alpha.example', 'https://beta.example', 'https://gamma.example'];

	it('numbers cited URLs in appearance order, not fetch order', () => {
		// beta appears before alpha in the prose — it should get [1].
		const text =
			'First point [source](https://beta.example) and then [source](https://alpha.example).';
		const { content, citedUrls } = processCitations(text, fetched);
		expect(citedUrls).toEqual(['https://beta.example', 'https://alpha.example']);
		expect(content).toBe(
			'First point [\\[1\\]](https://beta.example) and then [\\[2\\]](https://alpha.example).'
		);
	});

	it('reuses the same number when a URL is cited more than once', () => {
		const text =
			'[source](https://alpha.example) then [source](https://beta.example) then [ref](https://alpha.example) again.';
		const { content, citedUrls } = processCitations(text, fetched);
		expect(citedUrls).toEqual(['https://alpha.example', 'https://beta.example']);
		expect(content).toContain('[\\[1\\]](https://alpha.example)');
		expect(content).toContain('[\\[2\\]](https://beta.example)');
		// The second alpha reference also becomes [1].
		expect(content.match(/\\\[1\\\]/g)?.length).toBe(2);
	});

	it('numbers citation-anchored links even when the URL was not fetched', () => {
		// The model sometimes cites a URL it only saw in a search snippet.
		// Those links still lead somewhere useful, so they get a citation
		// slot alongside the verified ones.
		const text =
			'Fetched [source](https://alpha.example) and snippet [source](https://random.example).';
		const { content, citedUrls } = processCitations(text, fetched);
		expect(citedUrls).toEqual(['https://alpha.example', 'https://random.example']);
		expect(content).toContain('[\\[1\\]](https://alpha.example)');
		expect(content).toContain('[\\[2\\]](https://random.example)');
	});

	it('keeps prose hyperlinks with non-citation anchor text untouched', () => {
		const text =
			'Verified [source](https://alpha.example) — also see [Wikipedia](https://en.wikipedia.org/wiki/X).';
		const { content, citedUrls } = processCitations(text, fetched);
		expect(citedUrls).toEqual(['https://alpha.example']);
		// Wikipedia link is prose, not a citation, so it stays intact.
		expect(content).toContain('[Wikipedia](https://en.wikipedia.org/wiki/X)');
		expect(content).toContain('[\\[1\\]](https://alpha.example)');
	});

	it('keeps the anchor text of a prose link to a fetched page', () => {
		// A model-written source list of `[Title](url)` lines used to render
		// as bare `[2]` `[3]` with nothing saying what each link was.
		const text = 'Claim [source](https://alpha.example).\n\n[Granite docs](https://beta.example)';
		const { content, citedUrls } = processCitations(text, fetched);
		expect(citedUrls).toEqual(['https://alpha.example', 'https://beta.example']);
		expect(content).toContain('[\\[1\\]](https://alpha.example)');
		expect(content).toContain('[Granite docs](https://beta.example)');
	});

	it('adds the hostname to a line that is only a numbered citation', () => {
		const text = 'Body.\n\n- [source](https://www.alpha.example/page)\n[2](https://beta.example)';
		const { content } = processCitations(text, fetched);
		expect(content).toBe(
			'Body.\n\n- [\\[1\\]](https://www.alpha.example/page) alpha.example\n[\\[2\\]](https://beta.example) beta.example'
		);
		expect(processCitations(content, fetched).content).toBe(content);
	});

	it('strips citation links whose URL is a breadcrumb display path', () => {
		// Models sometimes copy the snippet breadcrumb form as the URL,
		// e.g. "https://site.com › page › sub". Marked parses only up to
		// the first space, leaving broken link + trailing text in the
		// rendered output. The cleanup pass drops the whole citation.
		const text =
			'NHS list hit 7.75M [source](https://nhscampaign.org › issues › staff-shortages-copy-2). Meanwhile...';
		const { content, citedUrls } = processCitations(text, fetched);
		expect(content).toBe('NHS list hit 7.75M. Meanwhile...');
		expect(citedUrls).toEqual([]);
	});

	it('strips citation links with ellipsis-truncated breadcrumb URLs', () => {
		const text = 'A claim [source](https://example.com › ... › article-slug...). Done.';
		const { content } = processCitations(text, fetched);
		expect(content).toBe('A claim. Done.');
	});

	it('strips a model-written Sources section of [N] stubs', () => {
		const text = [
			'Main answer body with [source](https://alpha.example) inline.',
			'',
			'Sources',
			'',
			'[5]',
			'[3]',
			'[1]',
			'',
			'In short: the real conclusion.'
		].join('\n');
		const { content } = processCitations(text, fetched);
		expect(content).not.toMatch(/^Sources\s*$/m);
		expect(content).not.toMatch(/^\s*\[5\]\s*$/m);
		expect(content).not.toMatch(/^\s*\[3\]\s*$/m);
		expect(content).toContain('In short: the real conclusion.');
		expect(content).toContain('[\\[1\\]](https://alpha.example)');
	});

	it('keeps a "Sources" heading that introduces real prose', () => {
		// If the heading is followed by prose rather than [N] stubs,
		// the stripper leaves it alone — the user may have asked about
		// sources as a topic.
		const text = [
			'Answer body.',
			'',
			'Sources',
			'',
			'Our main sources of funding come from three sectors.'
		].join('\n');
		const { content } = processCitations(text, fetched);
		expect(content).toContain('Sources');
		expect(content).toContain('three sectors');
	});

	it('keeps clean URLs with query strings and fragments intact', () => {
		const text = 'Fact [source](https://alpha.example/page?a=1&b=2#section).';
		const { content, citedUrls } = processCitations(text, [
			'https://alpha.example/page?a=1&b=2#section'
		]);
		expect(citedUrls).toEqual(['https://alpha.example/page?a=1&b=2#section']);
		expect(content).toContain('https://alpha.example/page?a=1&b=2#section');
	});

	it('numbers citation-anchored links even when no URLs were fetched', () => {
		// With an empty fetched list, the anchor-text heuristic is the
		// only signal we have — but it's enough to keep the citation
		// clickable and numbered.
		const text = 'Claim [source](https://random.example) end.';
		const { content, citedUrls } = processCitations(text, []);
		expect(content).toBe('Claim [\\[1\\]](https://random.example) end.');
		expect(citedUrls).toEqual(['https://random.example']);
	});

	it('is idempotent — a second pass is a no-op', () => {
		const text = 'Citing [source](https://alpha.example).';
		const first = processCitations(text, fetched);
		const second = processCitations(first.content, fetched);
		expect(second.content).toBe(first.content);
		expect(second.citedUrls).toEqual(first.citedUrls);
	});

	it('returns the input unchanged when no citations are present', () => {
		const text = 'Just prose with no links.';
		const { content, citedUrls } = processCitations(text, fetched);
		expect(content).toBe(text);
		expect(citedUrls).toEqual([]);
	});

	it('produces clickable anchors when rendered through renderMarkdown', () => {
		const { content } = processCitations(
			'See [source](https://alpha.example) for details.',
			fetched
		);
		const html = renderMarkdown(content);
		expect(html).toContain('href="https://alpha.example"');
		expect(html).toContain('[1]');
	});
});

describe('stripThinkBlocks', () => {
	it('removes a closed reasoning block', () => {
		expect(stripThinkBlocks('<think>weighing options</think>PLAN OK')).toBe('PLAN OK');
	});

	it('removes a still-open reasoning block at the end', () => {
		// A turn that only ever reasons never gets its closing tag appended.
		expect(stripThinkBlocks('answer <think>still reasoning...')).toBe('answer ');
	});

	it('removes several blocks in one string', () => {
		expect(stripThinkBlocks('<think>a</think>one<think>b</think>two')).toBe('onetwo');
	});

	it('leaves content with no reasoning untouched', () => {
		expect(stripThinkBlocks('just an answer')).toBe('just an answer');
	});

	it('treats null and undefined as empty', () => {
		expect(stripThinkBlocks(null)).toBe('');
		expect(stripThinkBlocks(undefined)).toBe('');
	});
});

describe('finalizeStreamText reasoning handling', () => {
	it('strips a reasoning block so the verdict is left bare', () => {
		// The guided-planning verifier's "PLAN OK" is matched with startsWith,
		// so a retained <think> block made a clean verdict unrecognisable.
		expect(finalizeStreamText('<think>checking ordering</think>\n\nPLAN OK').content).toBe(
			'PLAN OK'
		);
	});

	it('strips a tool_call emitted inside a reasoning block, leaving no fragment', () => {
		// Reasoning is stripped before tool-call artifacts, so the nested call
		// goes with its block rather than leaving a stray tag behind.
		const raw = '<think>maybe <tool_call>{"name":"x"}</tool_call></think>done';
		expect(finalizeStreamText(raw).content).toBe('done');
	});
});

/**
 * The counterpart to stripThinkBlocks: same boundaries, both halves returned.
 * Every model path converges on this shape — the streaming folder wraps
 * reasoning deltas in tags, `combineReasoningAndContent` does the same to a
 * non-streamed response, and llama.cpp without `--reasoning-format` emits the
 * tags itself — so this one function is the whole reasoning/answer contract.
 */
describe('splitThinkChannels', () => {
	it('splits a closed block from the answer', () => {
		expect(splitThinkChannels('<think>weighing options</think>PLAN OK')).toEqual({
			reasoning: 'weighing options',
			answer: 'PLAN OK'
		});
	});

	it('keeps a still-open trailing block as reasoning', () => {
		// stripThinkBlocks discards this; here it is the live case — mid-stream
		// the closing tag has not arrived, and it is the only thing to show.
		expect(splitThinkChannels('answer <think>still reasoning...')).toEqual({
			reasoning: 'still reasoning...',
			answer: 'answer '
		});
	});

	it('joins several blocks as paragraphs, and the prose between them', () => {
		expect(splitThinkChannels('<think>a</think>one<think>b</think>two')).toEqual({
			reasoning: 'a\n\nb',
			answer: 'onetwo'
		});
	});

	it('treats text with no tags as all answer', () => {
		expect(splitThinkChannels('just an answer')).toEqual({
			reasoning: '',
			answer: 'just an answer'
		});
	});

	it('treats a reasoning-only response as all reasoning', () => {
		// A model that reasoned its way to EOS. The answer half is empty, which
		// is what makes the thinking share 100% rather than a divide-by-zero.
		expect(splitThinkChannels('<think>and so I conclude</think>')).toEqual({
			reasoning: 'and so I conclude',
			answer: ''
		});
	});

	it('agrees with stripThinkBlocks on the answer half', () => {
		// The two must never disagree about where a block ends: one feeds the
		// visible text, the other feeds the token accounting.
		for (const raw of [
			'<think>a</think>one<think>b</think>two',
			'answer <think>open...',
			'no tags at all',
			'<think>only</think>'
		]) {
			expect(splitThinkChannels(raw).answer).toBe(stripThinkBlocks(raw));
		}
	});

	it('treats null and undefined as empty', () => {
		expect(splitThinkChannels(null)).toEqual({ reasoning: '', answer: '' });
		expect(splitThinkChannels(undefined)).toEqual({ reasoning: '', answer: '' });
	});
});

describe('extractThinkBlocks', () => {
	it('returns the reasoning half, open block included', () => {
		expect(extractThinkBlocks('<think>a</think>ans')).toBe('a');
		expect(extractThinkBlocks('ans <think>b')).toBe('b');
		expect(extractThinkBlocks('no reasoning')).toBe('');
	});
});

describe('renderMarkdown image handling', () => {
	const CACHED = 'https://upload.wikimedia.org/panda.jpg';
	const resolved = {
		figureFor: (url: string, alt: string) =>
			url === CACHED
				? `<figure class="chat-image"><img src="haruspex-img://localhost/abc" alt="${alt}"></figure>`
				: null
	};

	it('replaces a resolved image with its cached figure', () => {
		const html = renderMarkdown(`Look:\n\n![a panda](${CACHED})`, resolved);
		expect(html).toContain('figure');
		expect(html).toContain('haruspex-img://localhost/abc');
		expect(html).toContain('a panda');
	});

	// The guarantee the whole design exists for: a remote URL must never reach
	// an <img src>, or the webview would contact the host directly and bypass
	// the user's proxy. The CSP enforces this a second time.
	it('renders nothing for a remote URL that is not resolved', () => {
		const html = renderMarkdown('![x](https://attacker.example/beacon.png)', resolved);
		expect(html).not.toContain('attacker.example');
		expect(html).not.toContain('<img');
	});

	it('renders nothing when no resolved map is supplied at all', () => {
		const html = renderMarkdown(`![a panda](${CACHED})`);
		expect(html).not.toContain('<img');
		expect(html).not.toContain('upload.wikimedia.org');
	});

	it('leaves surrounding prose untouched when an image is dropped', () => {
		const html = renderMarkdown('Before.\n\n![x](https://nope.example/a.png)\n\nAfter.', resolved);
		expect(html).toContain('Before.');
		expect(html).toContain('After.');
		expect(html).not.toContain('nope.example');
	});

	// Python-sandbox plots arrive as data: URLs and are already local.
	it('still passes data: URLs through', () => {
		const html = renderMarkdown('![plot](data:image/png;base64,iVBORw0KGgo=)', resolved);
		expect(html).toContain('data:image/png;base64');
	});

	it('still drops a relative path the model invented', () => {
		const html = renderMarkdown('![plot](sine_wave.png)', resolved);
		expect(html).not.toContain('sine_wave.png');
	});
});

describe('renderMarkdown code-path links', () => {
	const link = makeCodePathLinker('/proj');
	const buttons = (html: string) =>
		[...html.matchAll(/data-path="([^"]*)"(?: data-line="(\d+)")?/g)].map((m) =>
			m[2] ? `${m[1]}:${m[2]}` : m[1]
		);

	it('links a path:line in backticks and in prose', () => {
		const html = renderMarkdown(
			'See `src/app.ts:42` and lib/util.ts:7, then README.md.',
			undefined,
			link
		);
		expect(buttons(html)).toEqual(['src/app.ts:42', 'lib/util.ts:7']);
		expect(html).toContain('data-action="code-path"');
		expect(html).toContain('<code>src/app.ts:42</code>');
	});

	it('drops the full stop that ends a sentence', () => {
		const html = renderMarkdown('I changed src/app.ts.', undefined, link);
		expect(buttons(html)).toEqual(['src/app.ts']);
		expect(html).toContain('</button>.');
	});

	it('makes absolute paths inside the folder relative, and leaves others plain', () => {
		const html = renderMarkdown(
			'Edited /proj/src/a.ts:3 but not /etc/app.conf or ../x/b.ts',
			undefined,
			link
		);
		expect(buttons(html)).toEqual(['src/a.ts:3']);
		expect(html).toContain('/etc/app.conf');
	});

	it('leaves URLs, versions and words alone', () => {
		const html = renderMarkdown(
			'Docs at https://example.com/src/a.ts and node 1.2.3, and/or Node.js at 12:30.',
			undefined,
			link
		);
		expect(buttons(html)).toEqual([]);
		expect(html).toContain('href="https://example.com/src/a.ts"');
	});

	it('turns a markdown link to a file in the folder into a button', () => {
		const html = renderMarkdown(
			'Made [bear](assets/bear/bear.glb), [**knight**](/proj/assets/knight/knight.glb) and [`a.ts`](src/a.ts:4).',
			undefined,
			link
		);
		expect(buttons(html)).toEqual([
			'assets/bear/bear.glb',
			'assets/knight/knight.glb',
			'src/a.ts:4'
		]);
		expect(html).toContain('>bear</button>');
		expect(html).toContain('<strong>knight</strong></button>');
		expect(html).toContain('<code>a.ts</code></button>');
		expect(html).not.toContain('<a ');
	});

	it('turns a link to a file at the top of the folder into a button', () => {
		const html = renderMarkdown('See [the stats file](stats.js).', undefined, link);
		expect(buttons(html)).toEqual(['stats.js']);
		expect(html).not.toContain('<a ');
	});

	it('leaves links to URLs, anchors and files outside the folder as links', () => {
		const html = renderMarkdown(
			'[site](https://example.com/a.ts), [top](#top), [conf](/etc/app.conf)',
			undefined,
			link
		);
		expect(buttons(html)).toEqual([]);
		expect(html).toContain('href="https://example.com/a.ts"');
		expect(html).toContain('href="/etc/app.conf"');
	});

	it('leaves code blocks alone', () => {
		const html = renderMarkdown('```ts\nimport x from "src/a.ts";\n```', undefined, link);
		expect(buttons(html)).toEqual([]);
	});

	it('is off without a linker, as in Chat', () => {
		const html = renderMarkdown('See `src/app.ts:42` and lib/util.ts:7.');
		expect(html).not.toContain('code-path');
		expect(html).toContain('<code>src/app.ts:42</code>');
	});
});

describe('codePathFromClick', () => {
	function clickOn(html: string, selector: string) {
		const host = document.createElement('div');
		host.innerHTML = html;
		const event = new MouseEvent('click', { bubbles: true, cancelable: true });
		Object.defineProperty(event, 'target', { value: host.querySelector(selector) });
		return { result: codePathFromClick(event), event };
	}

	it('reads the path and line of a code-path button, from a click on its text', () => {
		const { result, event } = clickOn(
			'<button data-action="code-path" data-path="src/a.ts" data-line="12"><code>src/a.ts:12</code></button>',
			'code'
		);
		expect(result).toEqual({ path: 'src/a.ts', line: 12 });
		expect(event.defaultPrevented).toBe(true);
	});

	it('gives no line when the button has none, and null off a button', () => {
		const plain = clickOn('<button data-action="code-path" data-path="b.ts">b</button>', 'button');
		expect(plain.result).toEqual({ path: 'b.ts', line: null });
		const off = clickOn('<p>text</p>', 'p');
		expect(off.result).toBeNull();
		expect(off.event.defaultPrevented).toBe(false);
	});
});

describe('Preview buttons beside page links', () => {
	it('adds one after an .html link when the linker marks it', () => {
		const link = makeCodePathLinker('/proj', { preview: true });
		const html = renderMarkdown('Open site/index.html or src/app.ts.', undefined, link);
		expect(html.match(/data-action="code-preview"/g)?.length).toBe(1);
		expect(html).toContain('data-action="code-preview" data-path="site/index.html"');
	});

	it('names the page a click on one is for', () => {
		const btn = document.createElement('button');
		btn.dataset.action = 'code-preview';
		btn.dataset.path = 'site/index.html';
		const inner = document.createElement('span');
		btn.appendChild(inner);
		document.body.appendChild(btn);
		let got: string | null = null;
		btn.addEventListener('click', (e) => (got = codePreviewFromClick(e)));
		inner.click();
		expect(got).toBe('site/index.html');
		btn.remove();
	});
});
