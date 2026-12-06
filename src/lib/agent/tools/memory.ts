/**
 * Structured-output tool for Settings → Memory's tidy-up, and the memory
 * categories.
 *
 * Category `'memory'` keeps it out of every default toolset — chat, shell and
 * code turns must never see it. It appears only when the tidy-up pins it in
 * via `toolAllowlist`. The extraction pass's own tools (`submit_memories`,
 * `resolve_memories`) live in `haruspex-core` (`memory_pipeline::prompts`).
 *
 * Per the CI grep guard, nothing under `tools/` may import `stores/chat`.
 */

import { registerTool } from '#lib/agent/tools/registry.ts';
import { toolResult } from '#lib/agent/tools/types.ts';

/** The four kinds of fact worth keeping between conversations. */
export const MEMORY_CATEGORIES = ['preference', 'fact', 'project', 'correction'] as const;

export type MemoryCategory = (typeof MEMORY_CATEGORIES)[number];

export const GROUP_MEMORIES_TOOL = 'group_memories';

/**
 * Settings → Memory's tidy-up: which stored memories say the same thing, and
 * the one sentence each group should become. The user approves every merge.
 */
registerTool({
	category: 'memory',
	schema: {
		type: 'function',
		function: {
			name: GROUP_MEMORIES_TOOL,
			description:
				'Report the groups of stored memories that say the same thing about the user, each ' +
				'with one sentence to replace them. Call this exactly once; an empty list is fine.',
			parameters: {
				type: 'object',
				properties: {
					groups: {
						type: 'array',
						items: {
							type: 'object',
							properties: {
								ids: {
									type: 'array',
									items: { type: 'string' },
									description: 'Two or more memory ids that are duplicates.'
								},
								content: {
									type: 'string',
									description:
										'One sentence, third person about the user, that keeps everything true ' +
										'from the group. Where they disagree, keep what is most likely right.'
								}
							},
							required: ['ids', 'content']
						}
					}
				},
				required: ['groups']
			}
		}
	},
	displayLabel: () => 'duplicate groups',
	async execute() {
		return toolResult('Groups recorded.');
	}
});
