/**
 * Reading and writing a tool's own files, as bytes: where they go, and how a
 * write is refused before anything is made.
 */
import { invoke } from '@tauri-apps/api/core';
import { errMessage } from '#lib/utils/error.ts';
import type { ToolContext } from '#lib/agent/tools/types.ts';
import { ctxWslDistroArg, fsWorkdir } from '#lib/agent/tools/_helpers.ts';
import { createdScope, trackWrite } from '#lib/agent/tools/_created.ts';

/**
 * Where such a tool reads and writes. A Code session's folder is its
 * boundary, as for `fs_write_text`: the workdir-relative commands refuse a
 * path outside it (a WSL one is reached through its distro's share). A
 * Shell turn writes wherever the shell is, through the absolute ones.
 */
export interface AssetIo {
	read(path: string): Promise<number[]>;
	write(path: string, bytes: number[], overwrite: boolean, dryRun: boolean): Promise<void>;
}

export function assetIo(ctx: ToolContext): AssetIo {
	const workdir = ctx.shellMode ? null : fsWorkdir(ctx);
	if (workdir) {
		const write = (relPath: string, bytes: number[], overwrite: boolean, dryRun: boolean) =>
			invoke<void>('fs_write_bytes', { workdir, relPath, bytes, overwrite, dryRun });
		const scope = createdScope(ctx);
		return {
			read: (relPath) => invoke<number[]>('fs_read_bytes', { workdir, relPath }),
			write: (relPath, bytes, overwrite, dryRun) =>
				dryRun
					? write(relPath, bytes, overwrite, dryRun)
					: trackWrite(scope, workdir, relPath, overwrite, () =>
							write(relPath, bytes, overwrite, dryRun)
						)
		};
	}
	const distro = ctxWslDistroArg(ctx);
	return {
		read: (path) => invoke<number[]>('fs_read_bytes_absolute', { path, ...distro }),
		write: (path, bytes, overwrite, dryRun) =>
			invoke('fs_write_bytes_absolute', { path, bytes, overwrite, dryRun, ...distro })
	};
}

/** Write (or with `dryRun`, check it could write) the PNG; the refusal, or null. */
export async function writeAsset(
	path: string,
	bytes: Uint8Array,
	overwrite: boolean,
	dryRun: boolean,
	io: AssetIo
): Promise<string | null> {
	try {
		await io.write(path, Array.from(bytes), overwrite, dryRun);
		return null;
	} catch (e) {
		const msg = errMessage(e);
		return /exists/i.test(msg)
			? `${path} already exists. Choose another name, or pass overwrite: true.`
			: `Could not write ${path}: ${msg}`;
	}
}
