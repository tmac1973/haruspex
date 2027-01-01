/**
 * The repo a Shell turn may take instructions from: the root of the repo the
 * shell sits in, once the user trusts it.
 *
 * An answer lasts, but only for the repo it was given about. It records the
 * repo's `origin` and its project skills, and the user is asked again when a
 * different repo turns up at the same path, or when a trusted repo gains a
 * skill: skills can run commands, and a new one arrives with a `git pull`
 * nobody reads. AGENTS.md edits don't ask again — in your own repo you make
 * them all the time, and it's guidance rather than something that runs.
 *
 * Who is asked: the window, and a page of a server with no window, where each
 * user answers for their own turns. A page of the desktop asks nothing and
 * records nothing: which repos are trusted there is set on that computer
 * (`remote_policy.rs`), and its turns go by the answer given in the window.
 * It is given a repo's skills and `AGENTS.md` only after a yes
 * (`owner::skills_rpc`).
 */

import { rpc } from '#lib/ipc/rpc.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import type { AgentsMd } from '#lib/ipc/gen/AgentsMd.ts';
import type { ProjectInstructions } from '#lib/ipc/gen/ProjectInstructions.ts';
import { askRepoTrust, type RepoTrustChange } from '#lib/stores/repoTrust.svelte.ts';
import { repoKey, repoTrust } from '#lib/skills/client.ts';
import { getSettings, updateSkills, type RepoTrust } from '#lib/stores/settings.ts';
import { loadAgentsMd } from '#lib/skills/agentsMd.ts';
import { settingsSaved } from '#lib/stores/settings/sqliteSync.ts';
import {
	hasDesktopWindow,
	isAdminSession,
	personalSettingsOnly
} from '#lib/stores/sessionRole.svelte.ts';

/**
 * Whether an answer given here is kept: in the window, and on a server with
 * no window for its administrator or one of its users. Any other device there
 * goes by the answer that is saved.
 */
export function keepsRepoTrust(): boolean {
	if (isTauriRuntime()) return true;
	return !hasDesktopWindow() && (isAdminSession() || personalSettingsOnly());
}

/** The repo `cwd` is in, or null. */
async function projectRoot(cwd: string): Promise<string | null> {
	return (await rpc.skills_project_root({ cwd }).catch(() => null)) ?? null;
}

function projectInfo(root: string): Promise<ProjectInstructions | null> {
	return rpc.skills_project_info({ root }).catch(() => null);
}

/** Record (or, with null, forget) the answer for `root`. */
export function setRepoTrust(root: string, answer: RepoTrust | null): void {
	const trustedRepos = { ...getSettings().skills.trustedRepos };
	if (answer) trustedRepos[repoKey(root)] = answer;
	else delete trustedRepos[repoKey(root)];
	updateSkills({ trustedRepos });
}

/** Keep the answer for `root`, flipping only whether it's trusted. */
export function setRepoTrusted(root: string, trusted: boolean): void {
	setRepoTrust(root, { ...getSettings().skills.trustedRepos[repoKey(root)], trusted });
}

/**
 * The trusted repo `cwd` is in, without asking: the slash autocomplete and a
 * job's skill picker must never pop the trust prompt, so a repo not yet
 * answered for has no project skills there until a Shell turn asks.
 */
export async function knownTrustedRoot(cwd: string | null): Promise<string | null> {
	if (!cwd) return null;
	const root = await projectRoot(cwd);
	return root && repoTrust(root) === true ? root : null;
}

/**
 * Count a project skill the user just approved as one the repo already had,
 * so saving it doesn't make the next turn ask about a new skill.
 */
export function noteProjectSkill(root: string, name: string): void {
	const known = getSettings().skills.trustedRepos[repoKey(root)];
	if (!known?.trusted || !known.skills || known.skills.includes(name)) return;
	setRepoTrust(root, { ...known, skills: [...known.skills, name].sort() });
}

/**
 * After the user approves an AGENTS.md for the repo at `root`. A repo never
 * asked about had nothing to trust, so the file the user just approved is
 * taken as trusted rather than asked about on the next turn. An earlier answer
 * stands, a "no" included.
 */
export async function trustApprovedAgentsMd(root: string): Promise<void> {
	if (getSettings().skills.trustedRepos[repoKey(root)]) return;
	const info = await projectInfo(root);
	// Skills the user hasn't seen still need the prompt.
	if (!info || info.skillNames.length > 0) return;
	setRepoTrust(root, { trusted: true, origin: info.origin, skills: [] });
}

/**
 * A remote's address without who signs in there. A browser gets one without
 * its password or token, and the saved one with that blanked, so the two
 * compare only by the rest.
 */
function address(origin: string | null): string | null {
	return origin && origin.replace(/^([a-z][a-z0-9+.-]*:\/\/)[^/?#]*@/i, '$1');
}

/**
 * What makes an earlier answer about this path out of date, or null. Answers
 * from before the origin and skills were recorded are taken as they stand.
 * Core holds each turn to the same rule (`turn_skills::trusted_project_root`),
 * so one started where nobody is asked goes without the repo.
 */
export function trustChange(known: RepoTrust, info: ProjectInstructions): RepoTrustChange | null {
	if (known.origin !== undefined && address(known.origin) !== address(info.origin)) {
		return { kind: 'origin', was: known.origin, now: info.origin };
	}
	if (known.trusted && known.skills) {
		const added = info.skillNames.filter((n) => !known.skills!.includes(n));
		if (added.length > 0) return { kind: 'skills', added };
	}
	return null;
}

/** The answer as it should now be stored: same verdict, current repo. */
function refreshed(known: RepoTrust, info: ProjectInstructions): RepoTrust {
	return { trusted: known.trusted, origin: info.origin, skills: info.skillNames };
}

function sameRecord(a: RepoTrust, b: RepoTrust): boolean {
	return (
		a.trusted === b.trusted &&
		a.origin === b.origin &&
		JSON.stringify(a.skills) === JSON.stringify(b.skills)
	);
}

/**
 * The trusted repo root for a shell in `cwd`, or null: outside a repo, a repo
 * the user declined, or one with nothing to contribute. Asks the user when a
 * repo with project skills or an `AGENTS.md` turns up for the first time, or
 * when an earlier answer no longer fits it (`trustChange`) — so it can wait on
 * a modal. Core reads the answer from the settings as the turn starts, so this
 * waits until it is saved.
 */
export async function trustedProjectRoot(cwd: string | null): Promise<string | null> {
	if (!cwd) return null;
	const root = await projectRoot(cwd);
	if (!root) return null;
	const info = await projectInfo(root);
	const known = getSettings().skills.trustedRepos[repoKey(root)];
	// Can't tell what's there: stand by the last answer rather than ask blind.
	if (!info) return known?.trusted ? root : null;
	// Nothing to trust: don't ask, and don't record an answer the user never gave.
	if (info.skillNames.length === 0 && !info.agentsMd) return null;
	return (await isTrusted(root, info, known)) ? root : null;
}

/** The answer for the repo at `root` as it is now, asked for when there is none that fits. */
async function isTrusted(
	root: string,
	info: ProjectInstructions,
	known: RepoTrust | undefined
): Promise<boolean> {
	const change = known ? trustChange(known, info) : null;
	if (!keepsRepoTrust()) return known?.trusted === true && !change;
	if (known && !change) {
		// Keep the record current, so a skill removed and later re-added, or
		// an answer from before origins were kept, is judged against today.
		const now = refreshed(known, info);
		if (!sameRecord(known, now)) setRepoTrust(root, now);
		// A skill approved just before this turn may still be on its way.
		await settingsSaved();
		return known.trusted;
	}
	const trusted = await askRepoTrust({
		root,
		skills: info.skillNames.length,
		agentsMd: info.agentsMd,
		change: change ?? undefined
	});
	setRepoTrust(root, { trusted, origin: info.origin, skills: info.skillNames });
	await settingsSaved();
	return trusted;
}

/**
 * `shellProject` without the trust prompt: what the repo in `cwd` gives a
 * Shell turn by the user's earlier answer alone.
 */
export async function knownShellProject(
	cwd: string | null
): Promise<{ root: string | null; agentsMd: AgentsMd | null }> {
	const root = await knownTrustedRoot(cwd);
	return { root, agentsMd: root ? await loadAgentsMd(root, cwd) : null };
}

/**
 * What a Shell turn in `cwd` takes from its repo: the trusted root (for
 * project skills, which only Code mode uses) and its `AGENTS.md`. Both empty
 * outside a trusted repo.
 */
export async function shellProject(
	cwd: string | null
): Promise<{ root: string | null; agentsMd: AgentsMd | null }> {
	const root = await trustedProjectRoot(cwd);
	return { root, agentsMd: root ? await loadAgentsMd(root, cwd) : null };
}
