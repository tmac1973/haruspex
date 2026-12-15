/**
 * The frontend's way to skills (`src-tauri/src/skills/`). Rust finds and
 * parses them; this decides which folders it may search and which of the
 * skills it finds a turn may use.
 *
 * Two rules live here so no caller has to remember them:
 *  - A project's skills are searched only when the user trusts that repo.
 *  - A skill reaches a turn only when it is usable: no parse error, not
 *    overridden by a same-named skill, and not switched off.
 */

import { invoke } from '@tauri-apps/api/core';
import { rpc } from '#lib/ipc/rpc.ts';
import type { BackendOverride } from '#lib/api.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import type { AgentsMdDraft } from '#lib/ipc/gen/AgentsMdDraft.ts';
import type { SkillDoc } from '#lib/ipc/gen/SkillDoc.ts';
import type { SkillDraft } from '#lib/ipc/gen/SkillDraft.ts';
import type { SkillSummary } from '#lib/ipc/gen/SkillSummary.ts';
import type { SkillWriteRequest } from '#lib/ipc/gen/SkillWriteRequest.ts';
import { getSettings } from '#lib/stores/settings.ts';
import { needsNotes, unmetFor, unmetNeed } from '#lib/skills/needs.ts';

/** A WSL distro's share: `\\wsl.localhost\<distro>\…`, `\\wsl$\…` or `\\?\UNC\…`. */
const WSL_SHARE = /^(?:\\\\\?\\UNC\\|\\\\)(?:wsl\.localhost|wsl\$)\\([^\\]+)(.*)$/i;

/**
 * What a repo's trust is recorded under (Settings → Skills): its root, or
 * for a repo inside a WSL distro, reached through the distro's share,
 * `wsl:<distro>:<linux path>` — one key however the share was spelled, and
 * the same from a Code session and a Shell tab in that distro.
 */
export function repoKey(root: string): string {
	const m = WSL_SHARE.exec(root);
	if (!m) return root;
	const linux = m[2].replace(/\\/g, '/').replace(/\/+$/, '');
	return `wsl:${m[1]}:${linux || '/'}`;
}

/**
 * A repo as a person reads it: `/home/tim/proj (Ubuntu)` for one inside a WSL
 * distro (given as a share path or its `repoKey`), the root itself otherwise.
 */
export function repoLabel(rootOrKey: string): string {
	const m = /^wsl:([^:]+):(.*)$/.exec(repoKey(rootOrKey));
	return m ? `${m[2]} (${m[1]})` : rootOrKey;
}

/**
 * Whether the user said yes to `root`'s instructions: true or false once
 * asked, undefined before.
 */
export function repoTrust(root: string): boolean | undefined {
	return getSettings().skills.trustedRepos[repoKey(root)]?.trusted;
}

/** The folders Rust may search: extra folders always, the project only if trusted. */
function searchArgs(projectRoot?: string | null) {
	return {
		extraDirs: getSettings().skills.extraDirs,
		projectRoot: projectRoot && repoTrust(projectRoot) === true ? projectRoot : null
	};
}

/** Every skill found, usable or not, for Settings. */
export function listSkills(projectRoot?: string | null): Promise<SkillSummary[]> {
	return rpc.skills_list(searchArgs(projectRoot));
}

/** Only for Code mode (`metadata.haruspex-mode: code`), such as `/init`. */
export function codeModeOnly(skill: SkillSummary): boolean {
	return skill.codeModeOnly;
}

/**
 * Skills a turn may use: parsed, not overridden, not switched off, outside
 * Code mode not one that needs it, not one whose backend is off, and in a
 * lean Chat turn not one that names a tool lean mode leaves out.
 */
export function usableSkills(all: SkillSummary[], codeMode = false): SkillSummary[] {
	const disabled = new Set(getSettings().skills.disabled);
	return all.filter(
		(s) =>
			!s.error &&
			!s.shadowed &&
			!disabled.has(s.name) &&
			(codeMode || !codeModeOnly(s)) &&
			!(codeMode ? unmetNeed(s.needs) : unmetFor(s))
	);
}

export function readSkill(name: string, projectRoot?: string | null): Promise<SkillDoc> {
	return rpc.skill_read({ name, ...searchArgs(projectRoot) });
}

/**
 * A skill as a turn loads it: the skill it builds on first (`withBase`), its
 * instructions, then what its backend can do now (`needsNotes`), so the
 * model reads them all together.
 */
export async function readSkillForTurn(
	name: string,
	projectRoot?: string | null
): Promise<SkillDoc> {
	const own = await readSkill(name, projectRoot);
	const doc = own.buildsOn ? await withBase(own, own.buildsOn, projectRoot) : own;
	const notes = await needsNotes(doc.needs);
	if (notes.length === 0) return doc;
	return {
		...doc,
		body: `${doc.body.trimEnd()}\n\nSet up now:\n${notes.map((n) => `- ${n}`).join('\n')}`
	};
}

/**
 * `doc` with the instructions of the skill it builds on ahead of its own, in
 * one block, so a skill that lists only its changes works on every model and
 * whether or not the model may load skills by itself. One level: Rust refuses
 * to save a skill whose base builds on another. The base's own files are not
 * listed, since `read_skill_file` reads only the skills in the conversation.
 */
async function withBase(
	doc: SkillDoc,
	baseName: string,
	projectRoot?: string | null
): Promise<SkillDoc> {
	let base: SkillDoc;
	try {
		base = await readSkill(baseName, projectRoot);
	} catch {
		return {
			...doc,
			body: `${doc.body.trimEnd()}\n\nThis skill builds on the "${baseName}" skill, which is not installed. Follow the steps above as far as they go, and tell the user it is missing.`
		};
	}
	return {
		...doc,
		body: [
			`This skill builds on the "${base.name}" skill. Follow its steps, with this skill's changes, which come after them and win where the two differ.`,
			`<base_skill name="${base.name}">\n${base.body.trim()}\n</base_skill>`,
			`Changes for "${doc.name}":`,
			doc.body.trim()
		].join('\n\n'),
		needs: [...new Set([...base.needs, ...doc.needs])]
	};
}

export function readSkillFile(
	name: string,
	path: string,
	projectRoot?: string | null
): Promise<string> {
	return invoke<string>('skill_read_file', { name, path, ...searchArgs(projectRoot) });
}

/**
 * Check what the model asked to write and build the `SKILL.md` to show the
 * user. Rejects with the reason the request was turned back.
 */
export function draftSkill(
	request: SkillWriteRequest,
	projectRoot?: string | null
): Promise<SkillDraft> {
	return invoke<SkillDraft>('skill_draft', { request, ...searchArgs(projectRoot) });
}

/** Write the text the user approved; resolves to the file written. */
export function saveSkill(
	request: SkillWriteRequest,
	text: string,
	projectRoot?: string | null
): Promise<string> {
	return invoke<string>('skill_save', { request, text, ...searchArgs(projectRoot) });
}

/** Where `write_agents_md` writes for a shell in `cwd`, and what is there now. */
export function draftAgentsMd(cwd: string): Promise<AgentsMdDraft> {
	return invoke<AgentsMdDraft>('agents_md_draft', { cwd });
}

/** Write the repo's AGENTS.md as the user approved it; resolves to its path. */
export function saveAgentsMd(cwd: string, text: string): Promise<string> {
	return invoke<string>('agents_md_save', { cwd, text });
}

/**
 * Whether the model sees the skill list and may load a skill by itself on
 * `backend` (the turn's override, or Settings when absent). `auto` keeps it
 * off for the `small-lean` tier (Lean Mode or <= 9B models, where multi-step
 * "notice, load, follow" struggles) and enables it for medium+ local and
 * remote models (e.g. Gemma 4 12B, Bonsai 27B, Qwen 3.6 35B, Qwen 3.8 Flash).
 */
export function skillsAutonomous(backend?: BackendOverride): boolean {
	const setting = getSettings().skills.autonomous;
	if (setting !== 'auto') return setting === 'on';
	return resolveBackendDescriptor(backend).capabilityTier !== 'small-lean';
}
