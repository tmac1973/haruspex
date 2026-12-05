import { describe, it, expect, vi } from 'vitest';

const settingsMock = vi.hoisted(() => ({ agentFeedbackEnabled: false }));

vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		overDefaults: true,
		settings: () => ({
			customSystemPrompt: '',
			sandboxEnabled: false,
			agentFeedbackEnabled: settingsMock.agentFeedbackEnabled
		}),
		hasEnabledEmailAccount: () => false,
		hasEnabledCalendarAccount: () => false,
		hasEnabledContactsAccount: () => false,
		// registry.ts reads this through the mcpNames predicate when filtering
		// schemas; the tool-description assertion below goes through getToolSchemas.
		startableMcpServers: () => [
			{
				id: 'sp-srv-1',
				label: 'GitHub',
				enabled: true,
				source: { kind: 'catalog', entryId: 'github' },
				secrets: {},
				toolEnabled: {},
				proxyUse: 'auto',
				setupComplete: true,
				addonProjects: [],
				access: { chat: true, code: true, shell: false }
			}
		]
	})
);

import { injectMessageHints, looksLikeFileOutputRequest } from './systemPrompt';
import { renderSlashMessage } from '#lib/skills/content.ts';
import type { ChatMessage } from '#lib/api.ts';

/**
 * Memory is a PARAMETER, not something this module fetches. Job runs, remote
 * guests and the shell assistant all build their prompts through here, and
 * the plan's "chat only" scope is enforced by that signature — a caller that
 * does not pass memories cannot receive them by accident.
 *
 * It rides the latest user message rather than the system prompt. Recall
 * changes from turn to turn, and llama-server reuses its cache only up to the
 * first token that differs: memory in the system message made a seven-turn
 * chat cost 20,957 prompt tokens instead of 83 on Qwen 3.5 9B.
 */
describe('injectMessageHints — memory section', () => {
	const section = '\n\nMEMORY — things you learned:\n- Prefers tabs.';
	const last = (messages: ChatMessage[]): string => String(messages.at(-1)?.content);
	const history: ChatMessage[] = [
		{ role: 'user', content: 'first question' },
		{ role: 'assistant', content: 'first answer' },
		{ role: 'user', content: 'second question' }
	];

	it('adds nothing when no memories are passed', () => {
		const out = injectMessageHints(history, { workingDir: null, exhaustiveResearch: false });
		expect(out).toBe(history);
	});

	it('adds nothing for a caller that passes an empty section', () => {
		const out = injectMessageHints(history, {
			workingDir: null,
			exhaustiveResearch: false,
			memorySection: ''
		});
		expect(out).toBe(history);
	});

	it('appends the section to the latest user message only', () => {
		const out = injectMessageHints(history, {
			workingDir: null,
			exhaustiveResearch: false,
			memorySection: section
		});
		expect(last(out)).toBe('second question' + section);
		expect(out.slice(0, -1)).toEqual(history.slice(0, -1));
		// A copy: the stored conversation never keeps a turn's memories.
		expect(history.at(-1)?.content).toBe('second question');
	});

	it('puts memory after the hints, so it stays the freshest context', () => {
		const out = injectMessageHints([{ role: 'user', content: 'best budget headphones?' }], {
			workingDir: null,
			exhaustiveResearch: false,
			memorySection: section
		});
		expect(last(out)).toContain('Include forums and owner reviews as sources.');
		expect(last(out).endsWith('- Prefers tabs.')).toBe(true);
	});

	it('reaches the text part of a message with an image', () => {
		const out = injectMessageHints(
			[
				{
					role: 'user',
					content: [
						{ type: 'image_url', image_url: { url: 'data:image/png;base64,AA==' } },
						{ type: 'text', text: 'what is this?' }
					]
				}
			],
			{ workingDir: null, exhaustiveResearch: false, memorySection: section }
		);
		expect(out.at(-1)?.content).toContainEqual({ type: 'text', text: 'what is this?' + section });
	});
});

/**
 * The prompt used to give two different answers to "when should I search?":
 * a header naming "products, current events, pricing, or recommendations",
 * and a rule below saying "factual questions". Those contradict, and a model
 * asked "tell me about monkeys" could satisfy the narrower one by not
 * searching at all — observed 1 run in 3 on Qwen 3.6 35B.
 */

/**
 * Images are a PARAMETER for the same reason memories are. The IMAGES block
 * must reach the Chat tab and nothing else — a job run, a remote guest and the
 * shell assistant all build their prompts through this function.
 */

describe('injectMessageHints', () => {
	const hinted = (content: string, exhaustiveResearch = false): string =>
		String(
			injectMessageHints([{ role: 'user', content }], { workingDir: null, exhaustiveResearch }).at(
				-1
			)?.content
		);
	const weather = renderSlashMessage(
		{
			name: 'weather',
			body: 'Note the warmest day and any records. Takes the best geocoder match.',
			dir: null,
			compatibility: null,
			files: [],
			filesTruncated: false,
			needs: [],
			buildsOn: null
		},
		'/weather Chicago'
	);

	it('asks for forums on a review question, and for depth with deep research on', () => {
		expect(hinted('best budget headphones?')).toContain(
			'Include forums and owner reviews as sources.'
		);
		expect(hinted('tell me about monkeys', true)).toContain('Research this thoroughly.');
	});

	it('leaves a skill run alone, whatever words the skill uses', () => {
		expect(hinted(weather)).toBe(weather);
		expect(hinted(weather, true)).toBe(weather);
	});
});

describe('looksLikeFileOutputRequest', () => {
	it.each([
		'Write a three-page report on the history of the bicycle as report.pdf in the working folder.',
		'Make a one-page PDF summary, summary.pdf, of the causes of World War I.',
		'Make a PDF, greek.pdf, with a short paragraph about Greek philosophy.',
		'Write a report-style PDF on A4 with a title and a contents page about renewable energy.',
		'Research the history of the Rosetta Stone and save it as report.docx.',
		'Now make a short slide deck from that report, as rosetta.pptx.',
		'Turn notes.txt into a PDF.',
		'Export the table to xlsx',
		'Create a spreadsheet of the prices'
	])('takes "%s" as asking for a file', (text) => {
		expect(looksLikeFileOutputRequest(text)).toBe(true);
	});

	it.each([
		// email_compose makes and attaches the PDF itself.
		"Email that notebook to sam@example.com as a PDF, subject 'Notes', with a one-line note.",
		"Using the work account, find the email with subject 'Haruspex test: notebook as PDF' and tell me its attachments.",
		'Summarise report.pdf for me.',
		'Write a summary of the PDF.',
		'Make a new notebook with a text card, an image card holding lighthouse.png from the working folder, and a file card holding summary.pdf.',
		'What does this spreadsheet say about March?'
	])('leaves "%s" alone', (text) => {
		expect(looksLikeFileOutputRequest(text)).toBe(false);
	});

	it('in lean mode, takes only what Lean + files can write', () => {
		const lean = { lean: true };
		expect(looksLikeFileOutputRequest('Save it as report.docx.', lean)).toBe(true);
		expect(looksLikeFileOutputRequest('Make a one-page PDF summary.', lean)).toBe(true);
		expect(
			looksLikeFileOutputRequest(
				'Now make a short slide deck from that report, as rosetta.pptx.',
				lean
			)
		).toBe(false);
		expect(looksLikeFileOutputRequest('Create a spreadsheet of the prices', lean)).toBe(false);
	});
});
