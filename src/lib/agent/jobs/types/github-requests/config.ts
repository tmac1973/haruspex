/** GitHub requests' settings, as the editor and the pipeline read them. */
import { badRepo } from '#lib/home/github.ts';

/** One watched repo and the user's checkout of it. */
export interface RepoCheckout {
	/** `owner/name`. */
	repo: string;
	/** A local clone whose `origin` is `repo`; requests work in worktrees of it. */
	checkout: string;
}

export interface GitHubRequestsConfig {
	repos: RepoCheckout[];
	/** Most requests acted on a day; null is no limit. */
	dailyLimit: number | null;
}

export const DEFAULT_DAILY_LIMIT = 5;
export const MAX_DAILY_LIMIT = 100;
export const MAX_REPOS = 20;

export function gitHubRequestsDefaults(): GitHubRequestsConfig {
	return { repos: [{ repo: '', checkout: '' }], dailyLimit: DEFAULT_DAILY_LIMIT };
}

/** The config stored on a job; anything missing or malformed takes its default. */
export function parseGitHubRequestsConfig(typeConfig: string | null): GitHubRequestsConfig {
	const out = gitHubRequestsDefaults();
	if (!typeConfig) return out;
	try {
		const raw = JSON.parse(typeConfig) as { repos?: unknown; dailyLimit?: unknown };
		if (Array.isArray(raw.repos)) {
			out.repos = raw.repos
				.filter((r): r is RepoCheckout => {
					const o = r as Partial<RepoCheckout> | null;
					return typeof o?.repo === 'string' && typeof o.checkout === 'string';
				})
				.map((r) => ({ repo: r.repo, checkout: r.checkout }));
		}
		if (raw.dailyLimit === null) out.dailyLimit = null;
		else if (typeof raw.dailyLimit === 'number' && raw.dailyLimit > 0) {
			out.dailyLimit = Math.floor(raw.dailyLimit);
		}
	} catch {
		// A config that doesn't parse runs on the defaults, and the editor shows them.
	}
	return out;
}

/** The repos with a name, trimmed. Blank rows are the editor's, not the job's. */
export function listedRepos(c: GitHubRequestsConfig): RepoCheckout[] {
	return c.repos
		.map((r) => ({ repo: r.repo.trim(), checkout: r.checkout.trim() }))
		.filter((r) => r.repo !== '' || r.checkout !== '');
}

export function gitHubRequestsConfigJson(c: GitHubRequestsConfig): string {
	return JSON.stringify({ repos: listedRepos(c), dailyLimit: c.dailyLimit });
}

/** The checkout for `repo` (case doesn't matter, as on GitHub), or null. */
export function checkoutFor(c: GitHubRequestsConfig, repo: string): string | null {
	const r = listedRepos(c).find((x) => x.repo.toLowerCase() === repo.toLowerCase());
	return r?.checkout || null;
}

/**
 * The first problem with a config, or null when it is fine. Whether each
 * checkout's `origin` is its repo needs git, so the editor shows that, and a
 * request on a wrong checkout fails as `worktree_failed`.
 */
export function gitHubRequestsProblem(
	c: GitHubRequestsConfig,
	ctx: { workingDir: string }
): string | null {
	const repos = listedRepos(c);
	if (repos.length === 0) return 'Add a repository.';
	if (repos.length > MAX_REPOS) return `A job can watch at most ${MAX_REPOS} repositories.`;
	const bad = badRepo(repos.map((r) => r.repo));
	if (bad !== null) return bad ? `"${bad}" is not owner/name.` : 'Type a repository as owner/name.';
	const names = repos.map((r) => r.repo.toLowerCase());
	const twice = names.find((n, i) => names.indexOf(n) !== i);
	if (twice) return `${twice} is listed twice.`;
	const noCheckout = repos.find((r) => !r.checkout);
	if (noCheckout) return `Choose a local checkout of ${noCheckout.repo}.`;
	if (
		c.dailyLimit !== null &&
		!(Number.isInteger(c.dailyLimit) && c.dailyLimit >= 1 && c.dailyLimit <= MAX_DAILY_LIMIT)
	) {
		return `The daily limit must be 1 to ${MAX_DAILY_LIMIT}, or No limit.`;
	}
	if (ctx.workingDir.trim()) return 'A GitHub requests job has no working directory.';
	return null;
}
