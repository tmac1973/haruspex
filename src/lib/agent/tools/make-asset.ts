/**
 * `make_asset`: the coding agent makes art for the project it is working on —
 * "a 32 px coin sprite in assets/" — and gets back a file made the way the
 * asset job makes one: transparent, cropped, sized, palette-reduced and
 * checked (`assets/single.ts`). It needs an image model; textures are drawn by
 * code, by core's `draw_texture`.
 *
 * Code mode only: the Code tab while its Sprites and icons helper is on
 * (`helpers/assets/helper.ts`), and the Shell assistant with Full access. Chat
 * has `generate_image` for pictures; this is for a project's files.
 */
import { errMessage } from '#lib/utils/error.ts';
import { registerTool } from '#lib/agent/tools/registry.ts';
import { toolError, toolResult, type ToolContext } from '#lib/agent/tools/types.ts';
import { ctxCwd } from '#lib/agent/tools/_helpers.ts';
import { resolveShellPath } from '#lib/utils/shellPath.ts';
import { assetIo, paletteFor, writeAsset, type Target } from '#lib/agent/tools/_assetIo.ts';
import { localWriteBlocked } from '#lib/agent/tools/_nestedSession.ts';
import { MAX_PENDING_IMAGES } from '#lib/agent/tools/fs-read.ts';
import {
	DEFAULT_SIZE,
	makeSingleAsset,
	type SingleAssetInput,
	type SingleKind
} from '#lib/assets/single.ts';
import { ImageBackendError } from '#lib/image/types.ts';
import { pngDataUrl as dataUrl } from '#lib/utils/base64.ts';

const KINDS: SingleKind[] = ['sprite', 'icon', 'image'];

interface ParsedInput {
	asset: Omit<SingleAssetInput, 'palette'>;
	path: string;
	paletteFrom: string | null;
}

/** The call's arguments, or what is wrong with them. */
function parseInput(args: Record<string, unknown>): ParsedInput | string {
	if (args.kind === 'texture' || args.kind === 'transition') {
		return 'Textures are drawn with draw_texture.';
	}
	const kind = KINDS.find((k) => k === args.kind);
	if (!kind) return `kind must be one of ${KINDS.join(', ')}.`;
	const prompt = typeof args.prompt === 'string' ? args.prompt.trim() : '';
	const path = typeof args.path === 'string' ? args.path.trim() : '';
	if (!prompt || !path) return 'make_asset needs "prompt" and "path".';
	const size = typeof args.size === 'number' && args.size > 0 ? Math.round(args.size) : undefined;
	const style = typeof args.style === 'string' ? args.style : undefined;
	const from = typeof args.palette_from === 'string' ? args.palette_from.trim() : '';
	// A tiling picture is the image model's; a pixel-art tile is draw_texture's.
	const seamless = kind === 'image' && args.seamless === true;
	return {
		asset: { kind, prompt, size, style, ...(seamless ? { seamless } : {}) },
		path,
		paletteFrom: from || null
	};
}

/** A sprite, icon or picture, drawn by the image backend. */
async function paintAsset(input: ParsedInput, target: Target, ctx: ToolContext) {
	const { path, overwrite, io } = target;
	// Refuse a path it could not write before spending a minute drawing.
	const unwritable = await writeAsset(path, new Uint8Array(), overwrite, true, io);
	if (unwritable) return toolResult(toolError(unwritable));

	const palette = await paletteFor(input.paletteFrom, target);
	if (typeof palette === 'string') return toolResult(palette);

	const started = Date.now();
	const tick = setInterval(
		() => ctx.onProgress?.(`Drawing… ${Math.round((Date.now() - started) / 1000)} s`),
		1000
	);
	let made;
	try {
		ctx.onProgress?.('Drawing…');
		made = await makeSingleAsset({ ...input.asset, palette }, { signal: ctx.signal });
	} catch (e) {
		if (e instanceof ImageBackendError && e.kind === 'cancelled') throw e;
		return toolResult(toolError(`Could not make it: ${errMessage(e)}`));
	} finally {
		clearInterval(tick);
	}

	const failed = await writeAsset(path, made.bytes, overwrite, false, io);
	if (failed) return toolResult(toolError(failed));

	const url = dataUrl(made.bytes);
	// So the assistant can look at what it made, and redo it if it's wrong.
	if (ctx.visionSupported !== false && ctx.pendingImages.length < MAX_PENDING_IMAGES) {
		ctx.pendingImages.push({ path, dataUrl: url });
	}
	return toolResult(
		[
			`Wrote ${path} (${made.width}×${made.height}, ${made.model}, seed ${made.seed}).`,
			made.checks.passed
				? 'It passed its checks.'
				: `It failed these checks: ${made.checks.failed.join(', ')} — look at it and decide whether to redo it.`,
			...made.notes
		].join(' '),
		url
	);
}

/** Where the call writes, or why it may not write here. */
async function targetFor(
	input: ParsedInput,
	args: Record<string, unknown>,
	ctx: ToolContext
): Promise<Target | string> {
	// The terminal may have walked off this machine (ssh, a container): the
	// file would land here while the model thinks it is over there.
	const elsewhere = await localWriteBlocked('make_asset', ctx);
	if (elsewhere) return elsewhere;
	// Relative to the shell's folder, or in the Code tab the session's.
	const cwd = ctxCwd(ctx);
	const path = resolveShellPath(input.path, cwd);
	return { path, overwrite: args.overwrite === true, io: assetIo(ctx), cwd };
}

registerTool({
	category: 'image',
	schema: {
		type: 'function',
		function: {
			name: 'make_asset',
			description:
				'Make an image file for the project: a sprite or icon made the way a game asset should be ' +
				'(transparent background, cropped, sized, reduced to a palette), or a plain picture. ' +
				'It uses the image generation in Settings → Image generation and takes 30 s to a few ' +
				'minutes. Pass palette_from with an existing asset to keep a set consistent.',
			parameters: {
				type: 'object',
				properties: {
					kind: { type: 'string', enum: KINDS, description: 'What to make.' },
					prompt: {
						type: 'string',
						description: 'The subject, in a short phrase: "a gold coin".'
					},
					path: {
						type: 'string',
						description:
							'Where to write the PNG, relative to the current directory or absolute. Its folder must exist.'
					},
					size: {
						type: 'number',
						description: `Target edge in px (sprite ${DEFAULT_SIZE.sprite}, icon ${DEFAULT_SIZE.icon} by default). Use the size the project uses.`
					},
					style: {
						type: 'string',
						description: 'One line of style, e.g. "16-bit pixel art, dark outlines".'
					},
					seamless: {
						type: 'boolean',
						description: 'Image only: make the picture tile edge to edge, for a painted material.'
					},
					palette_from: {
						type: 'string',
						description: "An existing image whose colours to draw in, to match a set's palette."
					},
					overwrite: { type: 'boolean', description: 'Replace an existing file. Default false.' }
				},
				required: ['kind', 'prompt', 'path']
			}
		}
	},
	displayLabel: (args) => `make ${String(args.kind ?? 'asset')}: ${String(args.path ?? '')}`,
	execute: async (args, ctx) => {
		const input = parseInput(args);
		if (typeof input === 'string') return toolResult(toolError(input));
		const target = await targetFor(input, args, ctx);
		if (typeof target === 'string') return toolResult(toolError(target));
		return paintAsset(input, target, ctx);
	}
});
