/**
 * How a loaded skill looks in the conversation, kept apart from the rest of
 * the skills code so the context budget can recognise it without importing
 * the IPC client.
 *
 * Every loaded skill is wrapped in `<skill_content name="…">`, the tag the
 * agentskills.io client guide suggests: the model can tell a skill's
 * instructions from other text, and the trimmer can leave them alone. Core
 * writes the same block for the skills its turns load
 * (`haruspex-core`'s `skills::content`); the two must change together.
 */

import type { SkillDoc } from '#lib/ipc/gen/SkillDoc.ts';

const OPEN = '<skill_content name="';

/** True when `text` carries a loaded skill. */
export function holdsSkillContent(text: string): boolean {
	return text.includes(OPEN);
}

/**
 * The skill a covered tool's call loaded in place of running
 * (`iteration::hold_for_skills` in `haruspex-core`), from that call's result;
 * null for any other result, including `load_skill`'s own.
 */
export function gatedSkill(tool: string, result: string): string | null {
	if (tool === 'load_skill' || !result.startsWith(OPEN)) return null;
	const end = result.indexOf('"', OPEN.length);
	return end > OPEN.length ? result.slice(OPEN.length, end) : null;
}

/** A skill's instructions as the model receives them. */
export function renderSkillContent(doc: SkillDoc): string {
	const lines = [`${OPEN}${doc.name}">`, doc.body.trim()];
	if (doc.dir) {
		lines.push(
			'',
			`Skill directory: ${doc.dir}`,
			'Paths in this skill are relative to that directory. Read its files with read_skill_file, or put them into the project with copy_skill_files.'
		);
	}
	if (doc.compatibility) lines.push(`Requirements: ${doc.compatibility}`);
	if (doc.files.length > 0) {
		lines.push('<skill_resources>');
		for (const f of doc.files) lines.push(`  <file>${f}</file>`);
		if (doc.filesTruncated) lines.push('  (more files not listed)');
		lines.push('</skill_resources>');
	}
	lines.push('</skill_content>');
	return lines.join('\n');
}

const CLOSE = '</skill_content>';

/** The line between a skill run by `/name` and what the user typed. */
function slashNote(name: string): string {
	return `The user ran the "${name}" skill. Do what its instructions above say, and only that: they replace your usual way of answering, including the search rules. Do not search the web, open pages or cite sources unless the skill or the request below asks for it. Follow them for this message:`;
}
/** Matches this note and the shorter one older messages were stored with. */
const SLASH_NOTE = /^\n\nThe user ran the "[^"]*" skill\.[^\n]*:\n\n/;

/**
 * The user message for `/name …`: the skill's instructions, then what the
 * user typed. Stored this way, so a later turn still has the skill, and the
 * trimmer leaves the message alone (`holdsSkillContent`).
 */
export function renderSlashMessage(doc: SkillDoc, typed: string): string {
	return `${renderSkillContent(doc)}\n\n${slashNote(doc.name)}\n\n${typed}`;
}

/**
 * What the user typed, without the skill a `/name` put ahead of it — for
 * showing the message, titling the chat, and anything else that wants the
 * request rather than the instructions. Other text comes back unchanged.
 */
export function typedText(text: string): string {
	if (!text.startsWith(OPEN)) return text;
	const end = text.indexOf(CLOSE);
	if (end < 0) return text;
	const after = text.slice(end + CLOSE.length);
	const note = SLASH_NOTE.exec(after);
	return note ? after.slice(note[0].length) : text;
}
