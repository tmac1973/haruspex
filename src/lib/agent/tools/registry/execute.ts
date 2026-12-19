import { textureFiles, transitionFiles } from '#lib/assets/texture.ts';
import type { ToolRegistration, ToolExecOutput, ToolContext } from '#lib/agent/tools/types.ts';
import { toolResult, toolError } from '#lib/agent/tools/types.ts';
import { coerceArgsToSchema } from '#lib/agent/tools/_coerce.ts';
import { heldByDelegate, writeOutsideLimit } from '#lib/agent/tools/_helpers.ts';
import { imageEntries } from '#lib/image/entries.ts';
import { videoEntries } from '#lib/videogen/entries.ts';
import { musicOn } from '#lib/music/entries.ts';
import {
	hasEnabledCalendarAccount,
	hasEnabledContactsAccount,
	getSettings
} from '#lib/stores/settings.ts';
import { mcpAccessRefusal } from '#lib/agent/tools/_mcpNames.ts';
import { memoryActive } from '#lib/stores/memory.svelte.ts';
import { PYTHON_UNAVAILABLE, pythonRuntimeMissing } from '#lib/sandbox/availability.ts';
import {
	READ_ONLY_REFUSAL,
	REMOTE_HANDOFF_REFUSAL,
	isCodeWriteTool
} from '#lib/agent/tools/_codeTabProfile.ts';
import { videoAvailable } from '#lib/video/binaries.ts';
import { skillGate } from '#lib/agent/tools/_skillGate.ts';
import { cameraAccessRefusal } from '#lib/agent/tools/_cameraGate.ts';
import { getTool, nearestToolName, resolveCall } from '#lib/agent/tools/registry/store.ts';
import { feedbackOn } from '#lib/agent/tools/registry/policy.ts';

/** The writes `ToolContext.writablePaths` limits by their `path` (check_3d's is its host's). */
const LIMITED_WRITES = new Set(['fs_write_text', 'fs_edit_text']);

function backendRefusal(off: boolean, offText: string, what: string, ctx: ToolContext) {
	if (off) return offText;
	return ctx.interactive ? null : `${what} is only available in a conversation with the user.`;
}

function generationRefusal(reg: ToolRegistration, ctx: ToolContext): string | null {
	const s = getSettings();
	if (reg.category === 'image') {
		if (imageEntries().length === 0 && reg.schema.function.name !== 'make_asset') {
			return 'Image generation is not set up. The user can add an image model in Settings → Image generation.';
		}
		if (!ctx.interactive) {
			return 'Image generation is only available in a conversation with the user.';
		}
	}
	if (reg.category === 'video') {
		if (!s.videoEditingEnabled) {
			return 'Video tools are off. The user can turn them on in Settings → Video editing.';
		}
		if (!ctx.interactive) return 'Video tools are only available in a conversation with the user.';
		if (ctx.shellMode) return 'Video tools work in Chat and the Code tab, not the Shell tab.';
		if (!ctx.workingDir) return 'Video tools need a working folder. The user can pick one.';
		if (!videoAvailable()) {
			return 'Video tools need ffmpeg, ffprobe and melt. The user can check Settings → Video editing.';
		}
	}
	if (reg.category === 'video-gen') {
		return backendRefusal(
			videoEntries().length === 0,
			'Video generation is off. The user can set it up in Settings → Video generation.',
			'Video generation',
			ctx
		);
	}
	if (reg.category === 'music') {
		return backendRefusal(
			!musicOn(),
			'Music generation is off. The user can add a music model in Settings → Music generation.',
			'Music generation',
			ctx
		);
	}
	return null;
}

async function generationOrSkill(
	reg: ToolRegistration,
	ctx: ToolContext
): Promise<ToolExecOutput | null> {
	const generation = generationRefusal(reg, ctx);
	if (generation) return toolResult(toolError(generation));
	return skillGate(reg.schema.function.name, ctx);
}

function heldWrite(name: string, args: Record<string, unknown>, ctx: ToolContext): string | null {
	const paths =
		name === 'fs_move'
			? [args.from, args.to]
			: name.startsWith('fs_write_') || name === 'fs_edit_text' || name === 'fs_delete'
				? [args.path]
				: [];
	for (const p of paths) {
		const refused = heldByDelegate(ctx, p);
		if (refused) return refused;
	}
	return null;
}

const PRE_SKILL_CATEGORY_CHECKS: Readonly<Record<string, (ctx: ToolContext) => string | null>> = {
	sandbox: () => {
		if (!getSettings().sandboxEnabled) {
			return 'Python sandbox is disabled. Enable it in Settings → Chat to run code.';
		}
		return pythonRuntimeMissing() ? PYTHON_UNAVAILABLE : null;
	},
	'memory-write': () =>
		memoryActive()
			? null
			: 'Long-term memory is off, or its embedding model has not been downloaded. ' +
				'Nothing was saved. The user can turn it on in Settings → Memory.',
	'harness-feedback': () =>
		feedbackOn()
			? null
			: 'Feedback on tools is off. The user can turn it on in Settings → Feedback.',
	skills: (ctx) => (ctx.skills ? null : 'Skills are not available in this conversation.'),
	'skills-write': (ctx) =>
		ctx.skills && ctx.interactive
			? null
			: 'Skills can only be saved in a conversation with the user in Chat or Shell.',
	calendar: () =>
		hasEnabledCalendarAccount()
			? null
			: 'No calendar account is set up. The user can add one in Settings → Integrations.',
	desktop: () =>
		getSettings().screenCaptureEnabled
			? null
			: 'Screen capture is off. The user can turn it on in Settings → Screen.',
	camera: (ctx) => cameraAccessRefusal(ctx)
};

function preSkillRefusal(reg: ToolRegistration, ctx: ToolContext): string | null {
	const check = PRE_SKILL_CATEGORY_CHECKS[reg.category];
	return check ? check(ctx) : null;
}

function postSkillRefusal(reg: ToolRegistration, name: string, ctx: ToolContext): string | null {
	if (reg.category === 'contacts' && !hasEnabledContactsAccount()) {
		return 'No contacts account is set up. The user can add one in Settings → Integrations.';
	}
	if (reg.category === 'mcp') {
		const refusal = mcpAccessRefusal(name, reg.readOnly === true, ctx);
		if (refusal) return refusal;
	}
	if ((reg.category === 'fs' || reg.category === 'exec') && !ctx.workingDir && !ctx.shellMode) {
		return 'No working directory set';
	}
	if (ctx.codeRemote && name === 'open_in_shell') return REMOTE_HANDOFF_REFUSAL;
	if (ctx.codeReadOnly && (isCodeWriteTool(name) || reg.category === 'skills-write')) {
		return READ_ONLY_REFUSAL;
	}
	return null;
}

async function runWithWriteGuard(
	reg: ToolRegistration,
	name: string,
	coerced: Record<string, unknown>,
	ctx: ToolContext
): Promise<ToolExecOutput> {
	const guard = ctx.codeWriteGuard && isCodeWriteTool(name) ? ctx.codeWriteGuard : null;
	if (!guard) return reg.execute(coerced, ctx);
	const refusal = await guard.acquire();
	if (refusal) return toolResult(toolError(refusal));
	const named = namedFiles(name, coerced);
	await guard.beforeWrite?.(named);
	const before = new Set(ctx.filesWrittenThisTurn);
	const out = await reg.execute(coerced, ctx);
	const changed = changedFiles(name, coerced, out, before, ctx.filesWrittenThisTurn);
	guard.changed(changed);
	await guard.afterWrite?.([...new Set([...named, ...changed])]);
	return out;
}

async function runTool(
	name: string,
	args: Record<string, unknown>,
	ctx: ToolContext
): Promise<ToolExecOutput> {
	const reg = getTool(name);
	if (!reg) {
		const hint = nearestToolName(name);
		return toolResult(toolError(`Unknown tool: ${name}${hint ? `. Did you mean ${hint}?` : ''}`));
	}
	const pre = preSkillRefusal(reg, ctx);
	if (pre) return toolResult(toolError(pre));

	const early = await generationOrSkill(reg, ctx);
	if (early) return early;

	const post = postSkillRefusal(reg, name, ctx);
	if (post) return toolResult(toolError(post));

	const coerced = coerceArgsToSchema(reg.schema.function.parameters, args);
	const limited = LIMITED_WRITES.has(name) ? writeOutsideLimit(ctx, coerced.path) : null;
	if (limited) return toolResult(toolError(limited));
	const held = heldWrite(name, coerced, ctx);
	if (held) return toolResult(toolError(held));

	return runWithWriteGuard(reg, name, coerced, ctx);
}

/** Execute a tool by name, following an alias. */
export async function executeTool(
	name: string,
	args: Record<string, unknown>,
	ctx: ToolContext
): Promise<ToolExecOutput> {
	const call = resolveCall(name, args);
	return runTool(call.name, call.args, ctx);
}

/**
 * The files a write tool's arguments name, before it runs: what a file
 * checkpoint saves. A tool that picks its own path is seen only afterwards.
 */
export function namedFiles(name: string, args: Record<string, unknown>): string[] {
	if (name === 'make_asset' && typeof args.path === 'string') {
		if (args.kind === 'transition') return transitionFiles(args.path);
		if (args.kind === 'texture') return textureFiles(args.path, args.variants);
	}
	return ['path', 'from', 'to']
		.map((k) => args[k])
		.filter((v): v is string => typeof v === 'string' && v.trim() !== '');
}

function changedFiles(
	name: string,
	args: Record<string, unknown>,
	out: ToolExecOutput,
	before: Set<string>,
	after: Set<string>
): string[] {
	if (name === 'fs_edit_text') {
		return out.result.startsWith('Edited ') && typeof args.path === 'string' ? [args.path] : [];
	}
	if (name === 'make_asset') {
		if (!out.result.startsWith('Wrote ') || typeof args.path !== 'string') return [];
		if (args.kind === 'transition') return transitionFiles(args.path);
		return args.kind === 'texture' ? textureFiles(args.path, args.variants) : [args.path];
	}
	return [...after].filter((p) => !before.has(p));
}

/**
 * A call's arguments as its executor will see them: coerced toward the tool's
 * schema (see _coerce.ts). Unknown tools pass through unchanged.
 */
export function coerceCallArguments(
	name: string,
	args: Record<string, unknown>
): Record<string, unknown> {
	const call = resolveCall(name, args);
	const reg = getTool(call.name);
	return reg ? coerceArgsToSchema(reg.schema.function.parameters, call.args) : args;
}

/** Extract a human-readable label from tool arguments for the step UI. */
export function getDisplayLabel(name: string, args: Record<string, unknown>): string {
	const call = resolveCall(name, args);
	const reg = getTool(call.name);
	if (!reg) return JSON.stringify(args).slice(0, 60);
	return reg.displayLabel(call.args);
}
