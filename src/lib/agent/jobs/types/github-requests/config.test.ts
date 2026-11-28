import { describe, expect, it } from 'vitest';
import {
	checkoutFor,
	gitHubRequestsConfigJson,
	gitHubRequestsDefaults,
	gitHubRequestsProblem,
	parseGitHubRequestsConfig,
	type GitHubRequestsConfig
} from './config.ts';

const ok: GitHubRequestsConfig = {
	repos: [{ repo: 'tmac/haruspex', checkout: '/home/t/haruspex' }],
	dailyLimit: 5
};
const problem = (c: Partial<GitHubRequestsConfig>, workingDir = '') =>
	gitHubRequestsProblem({ ...ok, ...c }, { workingDir });

describe('GitHub requests config', () => {
	it('round-trips through JSON without blank rows', () => {
		const c = { ...ok, repos: [...ok.repos, { repo: ' ', checkout: '' }] };
		expect(parseGitHubRequestsConfig(gitHubRequestsConfigJson(c))).toEqual(ok);
	});

	it('takes the defaults for a missing or broken config', () => {
		expect(parseGitHubRequestsConfig(null)).toEqual(gitHubRequestsDefaults());
		expect(parseGitHubRequestsConfig('{')).toEqual(gitHubRequestsDefaults());
		expect(parseGitHubRequestsConfig('{"repos":[1,{"repo":"a/b"}],"dailyLimit":-1}')).toEqual({
			repos: [],
			dailyLimit: 5
		});
		expect(parseGitHubRequestsConfig('{"dailyLimit":null}').dailyLimit).toBeNull();
	});

	it('accepts a good config', () => {
		expect(problem({})).toBeNull();
		expect(problem({ dailyLimit: null })).toBeNull();
	});

	it('refuses a config it cannot run', () => {
		expect(problem({ repos: [] })).toBe('Add a repository.');
		expect(problem({ repos: [{ repo: 'haruspex', checkout: '/x' }] })).toBe(
			'"haruspex" is not owner/name.'
		);
		expect(problem({ repos: [{ repo: '', checkout: '/x' }] })).toBe(
			'Type a repository as owner/name.'
		);
		expect(
			problem({
				repos: [
					{ repo: 'a/b', checkout: '/x' },
					{ repo: 'A/B', checkout: '/y' }
				]
			})
		).toBe('a/b is listed twice.');
		expect(problem({ repos: [{ repo: 'a/b', checkout: '' }] })).toBe(
			'Choose a local checkout of a/b.'
		);
		expect(problem({ dailyLimit: 0 })).toMatch(/daily limit/);
		expect(problem({}, '/some/dir')).toBe('A GitHub requests job has no working directory.');
	});

	it('finds the checkout whatever the case', () => {
		expect(checkoutFor(ok, 'TMAC/Haruspex')).toBe('/home/t/haruspex');
		expect(checkoutFor(ok, 'other/repo')).toBeNull();
	});
});
