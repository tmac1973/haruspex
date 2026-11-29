import type { JobTypeDefinition, JobValidateInput } from '#lib/agent/jobs/types/types.ts';
import Editor from '#lib/agent/jobs/types/github-requests/Editor.svelte';
import {
	gitHubRequestsConfigJson,
	gitHubRequestsDefaults,
	gitHubRequestsProblem,
	listedRepos,
	parseGitHubRequestsConfig,
	type GitHubRequestsConfig
} from '#lib/agent/jobs/types/github-requests/config.ts';
import {
	planGitHubRequestsSteps,
	resultSchema,
	runGitHubRequestsPipeline
} from '#lib/agent/jobs/types/github-requests/pipeline.ts';

export { SUPPORTED_VERBS } from '#lib/agent/jobs/types/github-requests/verbs.ts';

function missing({ config }: JobValidateInput): string[] {
	const c = config as unknown as GitHubRequestsConfig;
	return listedRepos(c).length === 0 ? ['Repositories'] : [];
}

export const gitHubRequestsJobType: JobTypeDefinition = {
	id: 'github_requests',
	label: 'GitHub requests',
	description:
		'Investigates or fixes GitHub issues when you comment /haruspex investigate or /haruspex fix on them.',
	badgeLabel: 'github',
	hasPlannedSteps: false,
	supportsSchedule: true,
	background: true,
	resultSchema,
	Editor,
	configDefaults: () => ({ ...gitHubRequestsDefaults() }),
	configFromJob: (typeConfig) => ({ ...parseGitHubRequestsConfig(typeConfig) }),
	configToJson: (config) => gitHubRequestsConfigJson(config as unknown as GitHubRequestsConfig),
	validate: (input) =>
		gitHubRequestsProblem(input.config as unknown as GitHubRequestsConfig, {
			workingDir: input.workingDir
		}),
	missingRequired: missing,
	persistSteps: () => [],
	planSteps: planGitHubRequestsSteps,
	runPipeline: runGitHubRequestsPipeline
};
