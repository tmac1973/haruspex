/**
 * The skills the model may load by itself, and the system-prompt section that
 * lists them, for the prompt the Shell tab measures before a turn.
 * `haruspex-core` runs the turn and decides the same from the same setting
 * (`model_picks_skills` in its `tools/native/skills.rs`), so the two must
 * change together.
 */

import type { BackendOverride } from '#lib/api.ts';
import { listSkills, skillsAutonomous, usableSkills } from '#lib/skills/client.ts';

/** A skill the model may load by itself, as the prompt lists it. */
export interface ListedSkill {
	name: string;
	description: string;
}

/**
 * The skills to list. Empty when the model shouldn't pick any by itself:
 * autonomous use is off for this backend, or no usable skill exists. A
 * failure to list skills costs the turn its list, not the turn.
 */
export async function prepareTurnSkills(opts: {
	backend?: BackendOverride;
	/** Code mode: the trusted repo (`trustedProjectRoot`) whose skills count. */
	projectRoot?: string | null;
	/** Code mode, which also lists the built-ins that need it (`/init`). */
	codeMode?: boolean;
}): Promise<ListedSkill[]> {
	if (!skillsAutonomous(opts.backend)) return [];
	const all = await listSkills(opts.projectRoot).catch(() => []);
	return usableSkills(all, opts.codeMode ?? false).map((s) => ({
		name: s.name,
		description: s.description
	}));
}

/** The system-prompt section listing the turn's skills; empty without any. */
export function skillsPromptSection(skills: ListedSkill[]): string {
	if (!skills.length) return '';
	const list = skills.map((s) => `- ${s.name}: ${s.description}`).join('\n');
	return `

SKILLS:
These skills hold instructions for specific tasks. When the request matches one, call load_skill with its name before you start, then follow what it says. A skill already in the conversation inside <skill_content> is loaded: follow it without calling load_skill.
${list}`;
}
