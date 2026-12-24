import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/svelte';
import { invoke } from '@tauri-apps/api/core';
import type { SkillSummary } from '#lib/ipc/gen/SkillSummary.ts';
import SkillsSection from './SkillsSection.svelte';
import { defaultSkills, getSettings, updateSettings, updateSkills } from '#lib/stores/settings.ts';
import { invokeRouter } from '#lib/testing/invoke.ts';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';

vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn(async () => '/picked/skills') }));

function skill(name: string, extra: Partial<SkillSummary> = {}): SkillSummary {
	return {
		name,
		description: `${name} description`,
		source: 'user',
		dir: `/data/skills/${name}`,
		license: null,
		compatibility: null,
		allowedTools: null,
		warnings: [],
		error: null,
		shadowed: false,
		createdByModel: false,
		codeModeOnly: false,
		forGuidedPlanning: false,
		needs: [],
		tools: [],
		...extra
	};
}

let listed: SkillSummary[];

const baseRoutes = {
	skills_list: () => listed,
	skill_read: { name: 'deploy', body: 'Run it.', files: [] },
	skill_delete_user: () => {
		listed = listed.filter((s) => s.name !== 'deploy');
		return undefined;
	}
};

beforeEach(() => {
	vi.clearAllMocks();
	updateSkills({ ...defaultSkills, trustedRepos: {} });
	listed = [
		skill('deploy', { createdByModel: true }),
		skill('broken', { source: 'extra', error: 'no description', description: '' }),
		skill('shared', { source: 'shared', warnings: ['name does not match its folder "x"'] })
	];
	vi.mocked(invoke).mockImplementation(invokeRouter(baseRoutes, undefined));
});

describe('Settings → Skills', () => {
	it('lists skills with their source, problems and badges', async () => {
		render(SkillsSection);
		await screen.findByText('deploy');
		screen.getByText('Written by the model');
		screen.getByText('Not usable: no description.');
		screen.getByText('name does not match its folder "x"');
		// Only skills in Haruspex's own folder can be deleted.
		expect(screen.getAllByText('Delete')).toHaveLength(1);
	});

	it('lists a skill that has the same warning twice', async () => {
		const warning = 'metadata "haruspex-tools" names "a.b", which is not a tool name; ignored';
		listed.push(skill('twice', { warnings: [warning, warning] }));
		render(SkillsSection);
		await screen.findByText('twice');
		expect(screen.getAllByText(warning)).toHaveLength(2);
	});

	it('says why a skill whose backend is off is not offered', async () => {
		updateSettings({ musicModels: [] });
		listed.push(skill('write-song', { needs: ['music'] }));
		render(SkillsSection);
		await screen.findByText('Not offered: Needs a music backend: Settings → Music generation.');
	});

	it('labels shipped skills, and restores an edited or deleted one', async () => {
		listed.push(skill('plan-2d-game'), skill('init'));
		const shipped = [
			{ name: 'init', state: 'installed' },
			{ name: 'plan-2d-game', state: 'edited' },
			{ name: 'plan-web-app', state: 'deleted' }
		];
		vi.mocked(invoke).mockImplementation(
			invokeRouter({ ...baseRoutes, skills_shipped: shipped }, undefined)
		);
		render(SkillsSection);
		await screen.findByText('Shipped with Haruspex');
		screen.getByText('Shipped with Haruspex, edited');
		// Only the edited one has something to restore.
		await fireEvent.click(screen.getByText('Restore'));
		await fireEvent.click(await screen.findByText('Restore skill'));
		expect(invoke).toHaveBeenCalledWith('skill_restore_shipped', { name: 'plan-2d-game' });
		await fireEvent.click(screen.getByText('Restore deleted shipped skills'));
		expect(invoke).toHaveBeenCalledWith('skill_restore_shipped', { name: null });
	});

	it('switches a skill off and on', async () => {
		render(SkillsSection);
		await screen.findByText('deploy');
		const toggle = screen.getAllByRole('checkbox')[0] as HTMLInputElement;
		await fireEvent.click(toggle);
		expect(getSettings().skills.disabled).toEqual(['deploy']);
		await fireEvent.click(toggle);
		expect(getSettings().skills.disabled).toEqual([]);
	});

	it('deletes a user skill after confirming', async () => {
		render(SkillsSection);
		await fireEvent.click(await screen.findByText('Delete'));
		await fireEvent.click(await screen.findByText('Delete skill'));
		expect(invoke).toHaveBeenCalledWith('skill_delete_user', { name: 'deploy' });
		await waitFor(() => expect(screen.queryByText('deploy')).toBeNull());
	});

	it('adds and removes extra folders', async () => {
		render(SkillsSection);
		await fireEvent.click(await screen.findByText('Add ~/.claude/skills'));
		await fireEvent.click(screen.getByText('Add folder…'));
		await waitFor(() =>
			expect(getSettings().skills.extraDirs).toEqual(['~/.claude/skills', '/picked/skills'])
		);
		await fireEvent.click(screen.getAllByText('Remove')[0]);
		expect(getSettings().skills.extraDirs).toEqual(['/picked/skills']);
	});

	it('changes or forgets a repo decision', async () => {
		updateSkills({ trustedRepos: { '/code/repo': { trusted: true } } });
		render(SkillsSection);
		const select = (await screen.findByDisplayValue('Use')) as HTMLSelectElement;
		await fireEvent.change(select, { target: { value: 'ignore' } });
		expect(getSettings().skills.trustedRepos).toEqual({ '/code/repo': { trusted: false } });
		await fireEvent.click(screen.getByText('Forget'));
		expect(getSettings().skills.trustedRepos).toEqual({});
	});

	it('sets when the model uses skills', async () => {
		render(SkillsSection);
		const select = screen.getByDisplayValue('Automatic (remote models only)');
		await fireEvent.change(select, { target: { value: 'off' } });
		expect(getSettings().skills.autonomous).toBe('off');
	});

	it('lists from the server in a browser, without folder buttons', async () => {
		__setTransportRuntimeForTest('browser');
		const fetchMock = vi.fn(async (url: string) => {
			const body = url.endsWith('/skills_list') ? listed : [];
			return new Response(JSON.stringify(body), { status: 200 });
		});
		vi.stubGlobal('fetch', fetchMock);
		try {
			render(SkillsSection);
			await screen.findByText('deploy');
			expect(fetchMock).toHaveBeenCalledWith('/api/v1/rpc/skills_list', expect.anything());
			expect(screen.queryByText('Open skills folder')).toBeNull();
			expect(screen.queryByText('Folder')).toBeNull();
			expect(invoke).not.toHaveBeenCalled();
		} finally {
			vi.unstubAllGlobals();
			__setTransportRuntimeForTest(null);
		}
	});
});
