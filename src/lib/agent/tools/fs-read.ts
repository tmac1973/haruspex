import { rpc } from '#lib/ipc/rpc.ts';
import { invoke } from '@tauri-apps/api/core';
import type { IpcCommand } from '#lib/ipc/commands.ts';
import { fsWorkdir, labelArg, toolInvokeError, wslDistroArg } from '#lib/agent/tools/_helpers.ts';
import { resolveShellPath } from '#lib/utils/shellPath.ts';
import { registerTool } from '#lib/agent/tools/registry.ts';
import { isSpillFile } from '#lib/agent/tools/_ptyExec.ts';
import { unwatchedOomNote } from '#lib/shell/backgroundMemory.ts';
import { withLocalScopeNote } from '#lib/agent/tools/_nestedSession.ts';
import { toolError, toolResult } from '#lib/agent/tools/types.ts';

// Max images per turn. Each ~1024px image is ~500-800 image tokens for
// Qwen3.5-9B vision; batching more than this at once risks blowing out
// the KV cache and crashing llama-server. Exported so screen capture counts
// against the same budget — a screenshot costs the model exactly what an
// image read off disk does.
export const MAX_PENDING_IMAGES = 6;

// Regex for file extensions we can preview as a thumbnail inline. This is
// deliberately BROADER than the document-embed allow-list in Rust
// (src-tauri/crates/haruspex-services/src/fs_tools/images.rs `normalize_image_extension`, which only
// accepts png/jpg/jpeg/gif): previewing a webp/bmp/ico/tiff is fine, but
// embedding one into a .pptx/.odp is not.
const IMAGE_EXT_RE = /\.(png|jpe?g|gif|webp|bmp|ico|tiff?)$/i;
export { IMAGE_EXT_RE };

interface DirListing {
	path: string;
	entries: Array<{ name: string; is_dir: boolean; size: number }>;
	truncated: boolean;
}

function formatDirListing(listing: DirListing): string {
	const lines: string[] = [`Directory: ${listing.path}`];
	if (listing.entries.length === 0) {
		lines.push('(empty)');
	}
	for (const entry of listing.entries) {
		const marker = entry.is_dir ? '[DIR] ' : '      ';
		const size = entry.is_dir ? '' : ` (${entry.size} bytes)`;
		lines.push(`${marker}${entry.name}${size}`);
	}
	if (listing.truncated) {
		lines.push('... (listing truncated; more than 500 entries)');
	}
	return lines.join('\n');
}

/** Generic read wrapper — deduplicates the identical try/catch/invoke pattern. */
async function fsRead(
	command: IpcCommand,
	workdir: string,
	relPath: string,
	extra?: Record<string, unknown>
): Promise<string> {
	try {
		return await invoke<string>(command, { workdir, relPath, ...extra });
	} catch (e) {
		return toolInvokeError(command, e);
	}
}

/**
 * Shell-mode equivalent: invoke an `*_absolute` Tauri command with a
 * single `path` argument. The path must be absolute; the Rust side
 * enforces this.
 */
async function fsReadAbsolute(
	command: IpcCommand,
	path: string,
	extra?: Record<string, unknown>
): Promise<string> {
	try {
		return await invoke<string>(command, { path, ...extra, ...wslDistroArg() });
	} catch (e) {
		return toolInvokeError(command, e);
	}
}

/**
 * Pull optional 1-indexed `offset` (start line) and `limit` (max lines) out
 * of the model's args into an invoke-extra object. Both fs_read_text variants
 * accept them so the model can window a large file instead of pulling the
 * whole thing. Keys are omitted when absent so a plain read keeps its original
 * call shape (the Rust side defaults them to None).
 */
function readWindowArgs(args: Record<string, unknown>): Record<string, number> {
	const out: Record<string, number> = {};
	const num = (v: unknown) => (typeof v === 'number' && v > 0 ? Math.floor(v) : null);
	const offset = num(args.offset);
	const limit = num(args.limit);
	if (offset !== null) out.offset = offset;
	if (limit !== null) out.limit = limit;
	return out;
}

// --- Registration ---

registerTool({
	category: 'fs',
	schema: {
		type: 'function',
		function: {
			name: 'fs_list_dir',
			description:
				'List the files and subdirectories in a directory. In Chat mode, the path is relative to the working directory (use "." for the root). In Shell mode, use an absolute path (e.g. "/etc", "/var/log") or a relative one, which is resolved against the current shell directory.',
			parameters: {
				type: 'object',
				properties: {
					path: {
						type: 'string',
						description:
							'Directory path. Chat mode: relative to the working directory (use "." for the root). Shell mode: absolute, or relative to the current shell directory.'
					}
				},
				required: ['path']
			}
		}
	},
	displayLabel: (args) => (args.path as string) || '.',
	async execute(args, ctx) {
		const path = (args.path as string) ?? '.';
		try {
			const listing = ctx.shellMode
				? await invoke<DirListing>('fs_list_dir_absolute', {
						path: resolveShellPath(path, ctx.shellCwd),
						...wslDistroArg()
					})
				: await invoke<DirListing>('fs_list_dir', {
						workdir: fsWorkdir(ctx),
						relPath: path
					});
			// In Shell mode this listing is of the LOCAL filesystem even when the
			// terminal has moved onto another host — say so when that's the case.
			return toolResult(await withLocalScopeNote(formatDirListing(listing), ctx));
		} catch (e) {
			return toolResult(toolInvokeError('fs_list_dir', e));
		}
	}
});

registerTool({
	category: 'fs',
	schema: {
		type: 'function',
		function: {
			name: 'fs_read_text',
			description:
				'Read the contents of a text file (txt, md, csv, json, sh, yml, toml, log, conf, etc.). In Chat mode, the path is relative to the working directory. In Shell mode, use an absolute path (e.g. "/etc/nginx/nginx.conf") or a relative one, which is resolved against the current shell directory. Optionally read a window with offset (1-indexed start line) and limit (max lines) — large files are truncated otherwise. Do not use this for PDF, docx, xlsx, or image files — use format-specific tools instead.',
			parameters: {
				type: 'object',
				properties: {
					path: {
						type: 'string',
						description:
							'File path. Chat mode: relative to the working directory. Shell mode: absolute, or relative to the current shell directory.'
					},
					offset: {
						type: 'number',
						description: 'Optional 1-indexed line to start reading from.'
					},
					limit: {
						type: 'number',
						description: 'Optional maximum number of lines to read.'
					}
				},
				required: ['path']
			}
		}
	},
	// Surface the line range so repeated windowed reads of the same file read
	// as "reading lines 1-40, then 200-240" rather than looking like the model
	// is re-reading the whole file over and over.
	displayLabel: (args) => {
		const path = (args.path as string) ?? '';
		const offset =
			typeof args.offset === 'number' && args.offset > 0 ? Math.floor(args.offset) : null;
		const limit = typeof args.limit === 'number' && args.limit > 0 ? Math.floor(args.limit) : null;
		if (offset && limit) return `${path}:${offset}-${offset + limit - 1}`;
		if (offset) return `${path}:${offset}+`;
		if (limit) return `${path}:1-${limit}`;
		return path;
	},
	async execute(args, ctx) {
		const path = args.path as string;
		const window = readWindowArgs(args);
		// A command's spilled output is outside a Code session's folder, but
		// the command's result pointed the model at it.
		if (ctx.shellMode) {
			const abs = resolveShellPath(path, ctx.shellCwd);
			const text = await fsReadAbsolute('fs_read_text_absolute', abs, window);
			// A background command's log: say so if the memory cap killed it.
			const oom = await unwatchedOomNote(abs);
			return toolResult(await withLocalScopeNote(oom ? `${text}\n\n${oom}` : text, ctx));
		}
		const text = isSpillFile(path)
			? await fsReadAbsolute('fs_read_text_absolute', path, window)
			: await fsRead('fs_read_text', fsWorkdir(ctx)!, path, window);
		return toolResult(await withLocalScopeNote(text, ctx));
	}
});

registerTool({
	category: 'fs',
	schema: {
		type: 'function',
		function: {
			name: 'fs_read_pdf',
			description:
				'Extract text content from a PDF file. In Chat mode, the path is relative to the working directory. In Shell mode, use an absolute path or a relative one, which is resolved against the current shell directory. Fast but only works for PDFs with a proper text layer; for form PDFs or scanned documents, use fs_read_pdf_pages instead.',
			parameters: {
				type: 'object',
				properties: {
					path: {
						type: 'string',
						description:
							'PDF path. Chat mode: relative to the working directory. Shell mode: absolute, or relative to the current shell directory.'
					}
				},
				required: ['path']
			}
		}
	},
	displayLabel: labelArg('path'),
	async execute(args, ctx) {
		const path = args.path as string;
		const text = ctx.shellMode
			? await fsReadAbsolute('fs_read_pdf_absolute', resolveShellPath(path, ctx.shellCwd))
			: await fsRead('fs_read_pdf', fsWorkdir(ctx)!, path);
		return toolResult(text);
	}
});

registerTool({
	category: 'fs',
	requiresVision: true,
	schema: {
		type: 'function',
		function: {
			name: 'fs_read_pdf_pages',
			description:
				'Render PDF pages as images for visual reading. Use this for form PDFs, scanned documents, or when fs_read_pdf gives garbled output. Process one PDF at a time — respond before loading the next. Renders up to 5 pages.',
			parameters: {
				type: 'object',
				properties: {
					path: {
						type: 'string',
						description: 'Relative path to the PDF within the working directory.'
					}
				},
				required: ['path']
			}
		}
	},
	displayLabel: labelArg('path'),
	async execute(args, ctx) {
		if (ctx.pendingImages.length > 0) {
			return toolResult(
				toolError(
					`You already have ${ctx.pendingImages.length} image(s) pending. Respond about them first, then call fs_read_pdf_pages for the next PDF. Loading multiple PDFs as images in one turn crashes the inference server.`
				)
			);
		}
		try {
			const { renderPdfPages } = await import('#lib/agent/pdfRender.ts');
			const pages = await renderPdfPages(fsWorkdir(ctx)!, args.path as string);
			for (let i = 0; i < pages.length; i++) {
				ctx.pendingImages.push({
					path: `${args.path}#page${i + 1}`,
					dataUrl: pages[i]
				});
			}
			return toolResult(
				`Rendered ${pages.length} page${pages.length === 1 ? '' : 's'} of ${args.path} as images. They follow the tool results — read form fields, labels, values, and layout directly.`
			);
		} catch (e) {
			return toolResult(toolInvokeError('fs_read_pdf_pages', e));
		}
	}
});

registerTool({
	category: 'fs',
	schema: {
		type: 'function',
		function: {
			name: 'fs_read_docx',
			description:
				'Extract text content from a Microsoft Word (.docx) file in the working directory. Returns plain text with paragraph breaks preserved.',
			parameters: {
				type: 'object',
				properties: {
					path: {
						type: 'string',
						description: 'Relative path to the .docx file within the working directory.'
					}
				},
				required: ['path']
			}
		}
	},
	displayLabel: labelArg('path'),
	async execute(args, ctx) {
		return toolResult(await fsRead('fs_read_docx', fsWorkdir(ctx)!, args.path as string));
	}
});

registerTool({
	category: 'fs',
	schema: {
		type: 'function',
		function: {
			name: 'fs_read_xlsx',
			description:
				'Read data from an Excel spreadsheet (.xlsx) file in the working directory. Returns the data as CSV-formatted text. If the workbook has multiple sheets, specify one by name — otherwise the first sheet is returned and available sheet names are listed in the output header.',
			parameters: {
				type: 'object',
				properties: {
					path: {
						type: 'string',
						description: 'Relative path to the .xlsx file within the working directory.'
					},
					sheet: {
						type: 'string',
						description: 'Optional sheet name. If omitted, the first sheet is read.'
					}
				},
				required: ['path']
			}
		}
	},
	displayLabel: (args) => {
		const path = (args.path as string) || '';
		const sheet = args.sheet as string | undefined;
		return sheet ? `${path} (${sheet})` : path;
	},
	async execute(args, ctx) {
		return toolResult(
			await fsRead('fs_read_xlsx', fsWorkdir(ctx)!, args.path as string, {
				sheet: args.sheet
			})
		);
	}
});

registerTool({
	category: 'fs',
	requiresVision: true,
	schema: {
		type: 'function',
		function: {
			name: 'fs_read_image',
			description:
				'Look at an image file (png, jpg, webp, gif) in the working directory. You see it after the tool results.',
			parameters: {
				type: 'object',
				properties: {
					path: {
						type: 'string',
						description: 'Path relative to the working directory.'
					}
				},
				required: ['path']
			}
		}
	},
	displayLabel: labelArg('path'),
	async execute(args, ctx) {
		if (ctx.pendingImages.length >= MAX_PENDING_IMAGES) {
			return toolResult(
				toolError(
					`Too many images pending (${ctx.pendingImages.length}). Respond about the images you've already loaded before loading more — loading too many images in one turn exhausts the model context and crashes inference.`
				)
			);
		}
		const workdir = fsWorkdir(ctx);
		if (!workdir) return toolResult(toolError('No working directory set.'));
		try {
			const dataUrl = await rpc.fs_read_image({
				workdir,
				relPath: args.path as string
			});
			ctx.pendingImages.push({ path: args.path as string, dataUrl });
			return {
				result: `Image loaded: ${args.path}. The picture follows the tool results.`,
				thumbDataUrl: dataUrl
			};
		} catch (e) {
			return toolResult(toolInvokeError('fs_read_image', e));
		}
	}
});
