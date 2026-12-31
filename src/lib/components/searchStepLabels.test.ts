import { describe, it, expect } from 'vitest';
import { AGENT_CHECK_STEP } from '#lib/agent/steps.ts';
import { spokenStep, stepLabel, stepIcon } from './searchStepLabels';

describe('stepLabel', () => {
	it('quotes the query for search tools', () => {
		expect(stepLabel('web_search', 'cats')).toBe('Searching: "cats"');
		expect(stepLabel('image_search', 'cats')).toBe('Searching images: "cats"');
	});

	it("shows an MCP tool by its label, never its server's id", () => {
		const name = 'mcp__1753ca52__browser_take_screenshot';
		expect(stepLabel(name, 'Take a screenshot · Playwright')).toBe(
			'Take a screenshot · Playwright'
		);
		expect(stepLabel(name, name)).toBe('browser_take_screenshot');
		expect(stepLabel(name, '')).toBe('browser_take_screenshot');
	});

	it('uses the per-tool prefix for the rest', () => {
		expect(stepLabel('fetch_url', 'https://x')).toBe('Reading: https://x');
		expect(stepLabel('fs_write_document', 'r.pdf')).toBe('Writing document: r.pdf');
		expect(stepLabel('fs_write_pdf', 'r.pdf')).toBe('Writing pdf: r.pdf');
		expect(stepLabel('fs_read_xlsx', 'data.xlsx')).toBe('Reading xlsx: data.xlsx');
		expect(stepLabel('fs_edit_text', 'a.txt')).toBe('Editing: a.txt');
		expect(stepLabel('fetch_url_images', 'https://x')).toBe('Scanning page for images: https://x');
	});

	it('renders agent check labels without a tool prefix', () => {
		expect(stepLabel(AGENT_CHECK_STEP, 'Finding real images')).toBe('Finding real images');
		expect(stepIcon(AGENT_CHECK_STEP)).toBe('\u{1F504}');
	});

	it('falls back to "<tool>: <query>" for unknown tools', () => {
		expect(stepLabel('mystery_tool', 'arg')).toBe('mystery_tool: arg');
	});
});

describe('spokenStep', () => {
	it('says what a search is for, when that can be said', () => {
		expect(spokenStep('web_search', 'cats')).toBe('searching the web for cats');
		expect(spokenStep('image_search', 'cats')).toBe('searching for pictures of cats');
		expect(spokenStep('web_search', 'x'.repeat(60))).toBe(
			`searching the web for ${'x'.repeat(60)}`
		);
	});

	it.each([
		['a long query', 'x'.repeat(61)],
		['a path', 'src/lib/audio'],
		['a Windows path', 'C:\\notes'],
		['a web address', 'https://example.com/a'],
		['a site', 'site:example.com tides'],
		['a file', 'opening hours.pdf'],
		['nothing', ' '],
		['the name of the tool, which core sends when there is nothing', 'web_search']
	])('leaves out %s', (_, query) => {
		expect(spokenStep('web_search', query)).toBe('searching the web');
	});

	it('never says what a page or a file is called', () => {
		expect(spokenStep('fetch_url', 'https://weather.example/today')).toBe('reading a web page');
		expect(spokenStep('fs_read_text', 'notes')).toBe('reading a file');
		expect(spokenStep('run_command', 'cargo test')).toBe('running a command');
	});

	it('says that a connected tool is used, and nothing of one it doesn’t know', () => {
		expect(spokenStep('mcp__1753ca52__browser_click', 'Click')).toBe('using a connected tool');
		expect(spokenStep('mystery_tool', 'arg')).toBeNull();
	});

	it('says an agent check in its own words', () => {
		expect(spokenStep(AGENT_CHECK_STEP, 'Finding real images')).toBe('finding real images');
		expect(spokenStep(AGENT_CHECK_STEP, '')).toBeNull();
	});
});

describe('stepIcon', () => {
	it('maps known tools to distinct icons', () => {
		expect(stepIcon('web_search')).toBe('\u{1F50D}');
		expect(stepIcon('research_url')).toBe('\u{1F9D0}');
		expect(stepIcon('todo_write')).toBe('\u{2611}\u{FE0F}');
	});

	it('matches fs_write / fs_list / fs_edit by prefix', () => {
		expect(stepIcon('fs_write_pdf')).toBe('\u{1F4DD}');
		expect(stepIcon('fs_list_dir')).toBe('\u{1F4C2}');
		expect(stepIcon('fs_edit_text')).toBe('✏️');
	});

	it('falls back to the generic document icon', () => {
		expect(stepIcon('mystery_tool')).toBe('\u{1F4C4}');
	});
});
