/**
 * The user's own checkout of a GitHub repo: the newest saved Code session's
 * folder whose `origin` is it. Home's Work on this and the GitHub requests
 * job's editor both start from it.
 */
import { invoke } from '@tauri-apps/api/core';
import { listCodeSessions } from '#lib/code/db.ts';

/** The newest saved Code session's folder that is a checkout of `repo`, or null. */
export async function checkoutOf(repo: string): Promise<string | null> {
	const saved = await listCodeSessions();
	// Host folders only: a WSL session's root is a path inside its distro.
	const roots = [
		...new Set(
			saved
				.filter((s) => !s.wsl_distro)
				.sort((a, b) => b.updated_at - a.updated_at)
				.map((s) => s.root)
		)
	];
	return invoke<string | null>('code_checkout_find', { repo, roots });
}
