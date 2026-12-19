/**
 * `check_3d`: the 3D helper's tool (Settings → Code → Helpers). The agent
 * writes a Three.js build module and this builds it in the sandbox, exports
 * the GLB and returns a report and a six-view render sheet; or it checks a
 * .glb/.gltf made another way (Blender) and returns the same. No model.
 * The call itself is `3d_model_checker_core`'s `runCheck3d`; this gives it the app's
 * files, its sandboxed frame and the agent's pending images.
 */
import { assetIo, writeAsset } from '#lib/agent/tools/_assetIo.ts';
import { ctxCwd, heldByDelegate, writeOutsideLimit } from '#lib/agent/tools/_helpers.ts';
import { READ_ONLY_REFUSAL } from '#lib/agent/tools/_codeTabProfile.ts';
import { MAX_PENDING_IMAGES } from '#lib/agent/tools/fs-read.ts';
import { registerTool } from '#lib/agent/tools/registry.ts';
import { toolError, toolResult, type ToolContext } from '#lib/agent/tools/types.ts';
import {
	CHECK_3D_DESCRIPTION,
	CHECK_3D_PARAMETERS,
	HISTORY_ARG,
	runCheck3d,
	type Check3dHost
} from '3d_model_checker_core/three/call';
import { MOTION_NOTE, SHEET_NOTE } from '3d_model_checker_core/three/load';
import { check3dFile } from '3d_model_checker_core/three/output';
import { runHiddenFrame } from '#lib/sandbox/hiddenFrame.ts';

export { MOTION_NOTE, SHEET_NOTE };

/**
 * The app as `check_3d`'s host, for a turn's `ToolContext`. A write outside
 * `ctx.writablePaths` is refused, and so is one to a file a running 3D
 * delegate owns (`heldByDelegate`); other code builds a host with a limit of
 * its own by passing a `ctx` that sets one.
 */
export function check3dHost(ctx: ToolContext): Check3dHost {
	const io = assetIo(ctx);
	const writeLimit = (path: string) => writeOutsideLimit(ctx, path) ?? heldByDelegate(ctx, path);
	return {
		read: (path) => io.read(path),
		write: async (path, bytes) => writeLimit(path) ?? writeAsset(path, bytes, true, false, io),
		writeLimit,
		cwd: ctxCwd(ctx),
		runFrame: runHiddenFrame,
		attachSheet: (path, png) => attachSheet(ctx, path, png),
		onProgress: ctx.onProgress,
		signal: ctx.signal
	};
}

async function executeCheck3d(args: Record<string, unknown>, ctx: ToolContext) {
	if (ctx.codeReadOnly) return toolResult(toolError(READ_ONLY_REFUSAL));
	const { verdict, ...call } = args;
	if (verdict === true) return toolResult(await check3dVerdict(call, ctx));
	const reply = await runCheck3d(call, check3dHost(ctx));
	if ('error' in reply) return toolResult(toolError(reply.error));
	return toolResult(reply.text, reply.png);
}

/**
 * The reply as data, for core's 3D delegate (`verdict: true`): its final
 * check, judged in code. No sheet goes to the model, and a stop of the turn
 * doesn't stop it.
 */
export async function check3dVerdict(
	args: Record<string, unknown>,
	ctx: ToolContext
): Promise<string> {
	const host: Check3dHost = {
		...check3dHost({ ...ctx, signal: undefined, onProgress: undefined }),
		attachSheet: () => false
	};
	// A verdict is data, not a turn's check: no history, no snapshot line.
	const call = { ...args };
	delete call[HISTORY_ARG];
	const reply = await runCheck3d(call, host);
	if ('error' in reply) return toolError(reply.error);
	return JSON.stringify({
		ok: reply.ok,
		text: reply.text,
		problems: reply.problems,
		png: reply.png ?? null
	});
}

/** Give the agent the sheet when its model can see it; whether it did. */
function attachSheet(ctx: ToolContext, path: string, png: string): boolean {
	if (ctx.visionSupported === false) return false;
	if (ctx.pendingImages.length >= MAX_PENDING_IMAGES) return false;
	ctx.pendingImages.push({ path, dataUrl: png });
	return true;
}

registerTool({
	category: 'fs',
	schema: {
		type: 'function',
		function: {
			name: 'check_3d',
			description: CHECK_3D_DESCRIPTION,
			parameters: CHECK_3D_PARAMETERS
		}
	},
	execute: executeCheck3d,
	// The model file: the step card links it (`SearchStep.svelte`).
	displayLabel: (args) => check3dFile(args) ?? String(args.path ?? '')
});
