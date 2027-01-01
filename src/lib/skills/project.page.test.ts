import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { getPendingRepoTrust, resolveRepoTrust } from '#lib/stores/repoTrust.svelte.ts';
import { __resetSessionRoleForTest, resolveSessionRole } from '#lib/stores/sessionRole.svelte.ts';
import { settingsSaved } from '#lib/stores/settings/sqliteSync.ts';
import { defaultSkills, updateSkills } from '#lib/stores/settings.ts';
import {
	keepsRepoTrust,
	knownTrustedRoot,
	noteProjectSkill,
	setRepoTrust,
	shellProject,
	trustedProjectRoot
} from './project';

const ROOT = '/srv/haruspex/bob/app';
const info = { skillNames: ['ship'], agentsMd: true, origin: 'https://h/app.git' };
const BOB = { scopes: { drive: true, settings: false }, user_id: 'bob-id', window: false };
const ADMIN = { scopes: { drive: true, settings: true, admin: true }, window: false };

/** What the page asked its host for, in order, and what it saved. */
let asked: string[];
let saved: Record<string, unknown>[];
let save: () => Promise<void>;

/** A page the host answers `/api/v1/session` with `role`. */
async function open(role: Record<string, unknown>): Promise<void> {
	const answers: Record<string, unknown> = {
		skills_project_root: ROOT,
		skills_project_info: info,
		skills_agents_md: { files: ['AGENTS.md'], text: 'rules', truncated: false, totalBytes: 5 }
	};
	vi.stubGlobal('fetch', async (url: string, init?: RequestInit) => {
		if (url === '/api/v1/session') return Response.json({ role: 'owner', ...role });
		const cmd = url.split('/').at(-1)!;
		asked.push(cmd);
		if (cmd === 'settings_update_section') {
			await save();
			saved.push(JSON.parse(String(init?.body)).payload.skills.trustedRepos);
		}
		return Response.json(answers[cmd] ?? null);
	});
	__setTransportRuntimeForTest('browser');
	await resolveSessionRole();
}

beforeEach(() => {
	updateSkills({ ...defaultSkills, trustedRepos: {} });
	(globalThis as { isTauri?: boolean }).isTauri = true;
	asked = [];
	saved = [];
	save = async () => {};
	__resetSessionRoleForTest();
});

afterEach(() => {
	delete (globalThis as { isTauri?: boolean }).isTauri;
	vi.unstubAllGlobals();
	__setTransportRuntimeForTest(null);
	__resetSessionRoleForTest();
});

describe('a page of a server with no window', () => {
	it.each([
		['a user', BOB],
		['its administrator', ADMIN]
	])('asks %s, and waits until the answer is saved', async (_, role) => {
		await open(role);
		let release = () => {};
		save = () => new Promise((done) => (release = done));
		let root: string | null | undefined;
		const turn = trustedProjectRoot(ROOT).then((r) => (root = r));
		await vi.waitFor(() => expect(getPendingRepoTrust()).toMatchObject({ root: ROOT, skills: 1 }));
		resolveRepoTrust(true);
		await vi.waitFor(() => expect(asked).toContain('settings_update_section'));
		await new Promise((r) => setTimeout(r, 0));
		expect(root).toBeUndefined();
		release();
		await turn;
		expect(root).toBe(ROOT);
		expect(saved).toEqual([
			{ [ROOT]: { trusted: true, origin: 'https://h/app.git', skills: ['ship'] } }
		]);
		expect(await knownTrustedRoot(ROOT)).toBe(ROOT);
	});

	it('waits for a skill just approved to be saved, as core reads the record', async () => {
		await open(BOB);
		setRepoTrust(ROOT, { trusted: true, origin: info.origin, skills: [] });
		await settingsSaved();
		let release = () => {};
		save = () => new Promise((done) => (release = done));
		noteProjectSkill(ROOT, 'ship');
		let root: string | null | undefined;
		const turn = trustedProjectRoot(ROOT).then((r) => (root = r));
		await vi.waitFor(() => expect(asked.at(-1)).toBe('skills_project_info'));
		await new Promise((r) => setTimeout(r, 0));
		expect(root).toBeUndefined();
		release();
		await turn;
		expect(root).toBe(ROOT);
		expect(saved.at(-1)).toMatchObject({ [ROOT]: { skills: ['ship'] } });
		expect(getPendingRepoTrust()).toBeNull();
	});

	it('keeps a no, and asks no more', async () => {
		await open(BOB);
		const turn = shellProject(ROOT);
		await vi.waitFor(() => expect(getPendingRepoTrust()).not.toBeNull());
		resolveRepoTrust(false);
		expect(await turn).toEqual({ root: null, agentsMd: null });
		expect(await shellProject(ROOT)).toEqual({ root: null, agentsMd: null });
		expect(getPendingRepoTrust()).toBeNull();
		expect(asked).not.toContain('skills_agents_md');
	});

	it('asks nothing of a device that may not keep the answer, which goes by the saved one', async () => {
		await open({ scopes: { drive: true, settings: false }, window: false });
		expect(keepsRepoTrust()).toBe(false);
		expect(await trustedProjectRoot(ROOT)).toBeNull();
		setRepoTrust(ROOT, { trusted: true, origin: info.origin, skills: ['ship'] });
		expect((await shellProject(ROOT)).agentsMd?.text).toBe('rules');
		// A skill the answer wasn't about waits for someone who may answer.
		setRepoTrust(ROOT, { trusted: true, origin: info.origin, skills: [] });
		expect(await trustedProjectRoot(ROOT)).toBeNull();
		expect(getPendingRepoTrust()).toBeNull();
		expect(asked).not.toContain('settings_update_section');
	});
});

describe('a page of the desktop', () => {
	const DESKTOP = { scopes: { drive: true, settings: true } };

	it('goes by the answer given in the window, and records nothing', async () => {
		await open(DESKTOP);
		expect(keepsRepoTrust()).toBe(false);
		expect(await shellProject(ROOT)).toEqual({ root: null, agentsMd: null });
		expect(await knownTrustedRoot(ROOT)).toBeNull();
		setRepoTrust(ROOT, { trusted: true, origin: info.origin, skills: ['ship'] });
		await settingsSaved();
		asked = [];
		expect((await shellProject(ROOT)).agentsMd?.text).toBe('rules');
		expect(await knownTrustedRoot(ROOT)).toBe(ROOT);
		expect(getPendingRepoTrust()).toBeNull();
		expect(asked).not.toContain('settings_update_section');
	});

	it('knows a repo whose remote holds a token, which a page never sees', async () => {
		await open(DESKTOP);
		const known = (origin: string) =>
			setRepoTrust(ROOT, { trusted: true, origin, skills: ['ship'] });
		known('https://[REDACTED]@h/app.git');
		expect(await trustedProjectRoot(ROOT)).toBe(ROOT);
		known('https://h/other.git');
		expect(await trustedProjectRoot(ROOT)).toBeNull();
	});
});
