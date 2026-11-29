/**
 * `create_skill` and `update_skill`: the model saving a procedure as a skill,
 * or improving one, when the user asks it to. And `write_agents_md`, which the
 * built-in `/init` skill saves the repo's AGENTS.md with, in Code mode only.
 *
 * Every write opens the approval modal with the full `SKILL.md`, which the
 * user can edit first. A request Rust turns back (a bad name, a name in use, a
 * skill that belongs to another tool) goes back to the model with the reason
 * and never reaches the user.
 *
 * Offered only in interactive Chat and Shell turns: those that carry
 * `ToolContext.skills` with someone there to approve. Not tied to the
 * autonomous-use setting, since "save that as a skill" is an explicit request.
 * The registry re-checks at execution, because a model can emit a call it was
 * never offered.
 *
 * Per the CI grep guard, nothing under `tools/` may import `stores/chat`.
 */

import type { SkillNeed } from '#lib/ipc/gen/SkillNeed.ts';
import type { SkillWriteRequest } from '#lib/ipc/gen/SkillWriteRequest.ts';
import { ctxHostCwd, waitOnUser } from '#lib/agent/tools/_helpers.ts';
import { draftAgentsMd, draftSkill, saveAgentsMd, saveSkill } from '#lib/skills/client.ts';
import { noteProjectSkill, trustApprovedAgentsMd } from '#lib/skills/project.ts';
import { askSkillApproval } from '#lib/stores/skillApproval.svelte.ts';
import { errMessage } from '#lib/utils/error.ts';
import { registerTool } from '#lib/agent/tools/registry.ts';
import {
	toolError,
	toolResult,
	type ToolContext,
	type ToolExecOutput
} from '#lib/agent/tools/types.ts';

export const CREATE_SKILL_TOOL = 'create_skill';
export const UPDATE_SKILL_TOOL = 'update_skill';
export const WRITE_AGENTS_MD_TOOL = 'write_agents_md';

const BODY_DESCRIPTION =
	'The instructions, in Markdown: the steps to follow and anything to watch for, written so they work without this conversation. With builds_on, only the changes to that skill.';

const NEEDS: SkillNeed[] = ['image', 'music', 'video', 'video-gen'];

/** The `needs` and `builds_on` properties both tools take. */
function metadataProperties(update: boolean) {
	const keep = update ? ' Leave it out to keep the current value; [] clears it.' : '';
	const keepBase = update ? ' Leave it out to keep the current value; "" clears it.' : '';
	return {
		needs: {
			type: 'array',
			items: { type: 'string', enum: NEEDS },
			description: `What must be on for the skill to run: an image backend, a music backend, the video tools (video) or a video model (video-gen). The skill is hidden while one is off. Give it when the skill uses those tools.${keep}`
		},
		builds_on: {
			type: 'string',
			description: `An existing skill this one adapts, such as a shipped one. Its instructions load ahead of this skill's, so the body lists only what differs: don't copy its steps. Use it when the user wants their own version of a skill.${keepBase}`
		}
	};
}

/**
 * The model's `needs` and `builds_on`, as the request takes them; a string
 * for anything it got wrong. Absent stays null, which an update keeps.
 */
function metadataArgs(
	args: Record<string, unknown>
): Pick<SkillWriteRequest, 'needs' | 'buildsOn'> | string {
	let needs: SkillNeed[] | null = null;
	if (args.needs !== undefined) {
		const raw = Array.isArray(args.needs) ? args.needs : [args.needs];
		const bad = raw.filter((n) => !NEEDS.includes(n as SkillNeed));
		if (bad.length > 0) {
			return `needs takes ${NEEDS.join(', ')}; not ${bad.map((b) => JSON.stringify(b)).join(', ')}.`;
		}
		needs = [...new Set(raw as SkillNeed[])];
	}
	const buildsOn = typeof args.builds_on === 'string' ? args.builds_on.trim() : null;
	return { needs, buildsOn };
}

registerTool({
	category: 'skills-write',
	schema: {
		type: 'function',
		function: {
			name: CREATE_SKILL_TOOL,
			description:
				'Save a procedure as a new skill the user can run later with /name. Use only when the user asks for a skill to be saved. The user reviews the text before it is saved.',
			parameters: {
				type: 'object',
				properties: {
					name: {
						type: 'string',
						description: 'Lowercase letters, digits and hyphens, e.g. deploy-check.'
					},
					description: {
						type: 'string',
						description: 'One or two sentences: what the skill does and when to use it.'
					},
					body: { type: 'string', description: BODY_DESCRIPTION },
					...metadataProperties(false),
					where: {
						type: 'string',
						enum: ['user', 'project'],
						description:
							"'project' saves it in this repo's .agents/skills/ for everyone working on it; 'user' (the default) keeps it to this user."
					}
				},
				required: ['name', 'description', 'body']
			}
		}
	},
	displayLabel: (args) => String(args.name ?? ''),
	execute: (args, ctx) =>
		writeSkill(ctx, args, {
			update: false,
			name: String(args.name ?? ''),
			description: typeof args.description === 'string' ? args.description : '',
			body: String(args.body ?? ''),
			project: args.where === 'project'
		})
});

registerTool({
	category: 'skills-write',
	schema: {
		type: 'function',
		function: {
			name: UPDATE_SKILL_TOOL,
			description:
				"Replace an existing skill's instructions, and optionally its description, needs or the skill it builds on. Use only when the user asks for a skill to be changed. The user reviews the change before it is saved.",
			parameters: {
				type: 'object',
				properties: {
					name: { type: 'string', description: 'The skill to change.' },
					description: {
						type: 'string',
						description: 'A new description. Leave it out to keep the current one.'
					},
					body: {
						type: 'string',
						description: `${BODY_DESCRIPTION} Replaces the current instructions in full.`
					},
					...metadataProperties(true)
				},
				required: ['name', 'body']
			}
		}
	},
	displayLabel: (args) => String(args.name ?? ''),
	execute: (args, ctx) =>
		writeSkill(ctx, args, {
			update: true,
			name: String(args.name ?? ''),
			description: typeof args.description === 'string' ? args.description : null,
			body: String(args.body ?? ''),
			project: false
		})
});

async function writeSkill(
	ctx: ToolContext,
	args: Record<string, unknown>,
	fields: Omit<SkillWriteRequest, 'needs' | 'buildsOn'>
): Promise<ToolExecOutput> {
	const metadata = metadataArgs(args);
	if (typeof metadata === 'string') {
		return toolResult(toolError(`Nothing was saved: ${metadata}`));
	}
	const request: SkillWriteRequest = { ...fields, ...metadata };
	// A repo's skills folder is only in reach from Code mode, where the turn
	// knows which repo it is in and the user trusts it.
	if (request.project && !ctx.codeMode) {
		return toolResult(
			toolError("Project skills can only be saved in Code mode. Leave out 'where'.")
		);
	}
	const projectRoot = ctx.skills?.projectRoot ?? null;
	let draft;
	try {
		draft = await draftSkill(request, projectRoot);
	} catch (e) {
		return toolResult(toolError(`Nothing was saved: ${errMessage(e)}.`));
	}
	let path = '';
	const result = await waitOnUser(ctx, () =>
		askSkillApproval(
			{
				kind: 'skill',
				update: request.update,
				name: request.name,
				dir: draft.dir,
				project: request.project,
				text: draft.text,
				current: draft.current,
				save: async (text) => {
					path = await saveSkill(request, text, projectRoot);
				}
			},
			ctx.signal
		)
	);
	if (result.kind === 'rejected') return declined(result.reason);
	if (request.project && projectRoot) noteProjectSkill(projectRoot, request.name);
	const edited = result.edited ? ' The user edited it before saving.' : '';
	return toolResult(
		`Saved the "${request.name}" skill to ${path}.${edited} The user can run it with /${request.name}.`
	);
}

function declined(reason: string): ToolExecOutput {
	const why = reason.trim();
	return toolResult(
		toolError(`The user declined, and nothing was saved.${why ? ` Their reason: ${why}` : ''}`)
	);
}

registerTool({
	category: 'skills-write',
	schema: {
		type: 'function',
		function: {
			name: WRITE_AGENTS_MD_TOOL,
			description:
				"Write the project's AGENTS.md at its root (the repo's root, or outside a repo the folder you are in), replacing the current one if there is one. Use for /init, or when the user asks for AGENTS.md to be written or changed. The user reviews the text before it is saved.",
			parameters: {
				type: 'object',
				properties: {
					content: { type: 'string', description: 'The whole file, in Markdown.' }
				},
				required: ['content']
			}
		}
	},
	displayLabel: () => 'AGENTS.md',
	// Asks every time, whatever Settings → Code says about auto-approving:
	// every later turn in the repo reads this file.
	async execute(args, ctx) {
		const cwd = ctxHostCwd(ctx);
		if (!ctx.codeMode || !cwd) {
			return toolResult(toolError('AGENTS.md can only be written in Code mode.'));
		}
		const content = String(args.content ?? '');
		if (!content.trim()) return toolResult(toolError('content is empty: give the whole file.'));
		let draft;
		try {
			draft = await draftAgentsMd(cwd);
		} catch (e) {
			return toolResult(toolError(`Nothing was saved: ${errMessage(e)}.`));
		}
		let path = '';
		const result = await waitOnUser(ctx, () =>
			askSkillApproval(
				{
					kind: 'agentsMd',
					update: draft.current !== null,
					name: 'AGENTS.md',
					dir: draft.path,
					project: true,
					text: content,
					current: draft.current,
					save: async (text) => {
						path = await saveAgentsMd(cwd, text);
					}
				},
				ctx.signal
			)
		);
		if (result.kind === 'rejected') return declined(result.reason);
		const read = await trustApprovedAgentsMd(cwd);
		const edited = result.edited ? ' The user edited it before saving.' : '';
		const next = read
			? ' Turns in this repo read it from the next one.'
			: " This repo's instructions are switched off, so turns won't read it until the user turns them on in Settings → Skills.";
		return toolResult(`Saved ${path}.${edited}${next}`);
	}
});
