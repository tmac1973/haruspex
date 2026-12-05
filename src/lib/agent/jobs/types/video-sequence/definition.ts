import { videoEntries } from '#lib/videogen/entries.ts';
import type { JobTypeDefinition } from '#lib/agent/jobs/types/types.ts';
import { refreshVideoBinaries, videoToolsOn } from '#lib/video/binaries.ts';
import { parseSequenceSpec } from '#lib/sequence/spec/parse.ts';
import {
	configDefaults,
	configProblem,
	configToJson,
	parseConfig,
	specPathFor,
	MAX_REANCHOR,
	type VideoSequenceConfig
} from '#lib/agent/jobs/types/video-sequence/config.ts';
import Editor from '#lib/agent/jobs/types/video-sequence/Editor.svelte';

/** Whether a run can start: the video tools on and video generation set up. */
export async function sequenceAvailable(): Promise<boolean> {
	if (videoEntries().length === 0) return false;
	await refreshVideoBinaries().catch(() => null);
	return videoToolsOn();
}

const asConfig = (c: Record<string, unknown>) => c as unknown as VideoSequenceConfig;

export const videoSequenceJobType: JobTypeDefinition = {
	id: 'video_sequence',
	label: 'Video sequence',
	description:
		'Turns a brief into one long generated video: sections of chained clips, joins, sound, and a Shotcut or Kdenlive project.',
	hasPlannedSteps: false,
	// The interview and the spec checkpoint wait on the user.
	supportsSchedule: false,
	available: sequenceAvailable,
	workingDirPlaceholder: 'The series or episode folder the video goes in',
	Editor,
	configDefaults: () => ({ ...configDefaults() }),
	configFromJob: (typeConfig) => ({ ...parseConfig(typeConfig) }),
	configToJson: (config) => configToJson(asConfig(config)),
	validate: ({ workingDir, config }) => configProblem(asConfig(config), workingDir),
	missingRequired: ({ config }) => (asConfig(config).brief.trim() ? [] : ['Brief']),
	propose: {
		settings: {
			episode_dir: {
				help: 'The episode folder, relative to the working folder. Empty when the working folder is the episode.'
			},
			run_mode: {
				help: 'attended asks what the brief leaves open and stops to show the spec; unattended does neither. Default attended.',
				values: ['attended', 'unattended']
			},
			section_start: {
				help: "How each generated section's first clip starts: still (a keyframe from the image backend) or prompt (text to video). Later clips continue from the last frame either way. Default still.",
				values: ['still', 'prompt']
			},
			vision_checks: { help: 'Check each seam with a vision model. Default true.' },
			reanchor_every: {
				help: `End every this-many clips of a section on a fresh still, 0 to ${MAX_REANCHOR}; only with section_start still. Default 6.`
			},
			editor: {
				help: 'The project editor; empty for Settings → Video editing.',
				values: ['', 'shotcut', 'kdenlive']
			}
		},
		brief: (draft, brief) => ({ ...draft, config: { ...draft.config, brief } }),
		spec: {
			path: (config) => specPathFor(parseConfig(JSON.stringify(config))),
			problems: (text) => parseSequenceSpec(text).problems
		}
	},
	// Every clip is on disk as soon as it is made: running again carries on.
	canResume: (run) => run.status === 'failed' || run.status === 'cancelled'
};
