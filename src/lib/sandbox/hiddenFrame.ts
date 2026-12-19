import { invoke } from '@tauri-apps/api/core';
import { artifactUrl } from '#lib/sandbox/artifactUrl.ts';
import { runFrameAt } from '#lib/sandbox/frameAt.ts';
import type { FrameOptions } from '3d_model_checker_core/three/frame';

/**
 * Run model-written HTML in a sandboxed, off-screen iframe on the
 * `haruspex-artifact:` scheme, the way `ArtifactFrame.svelte` shows a plot:
 * an opaque origin that reaches neither the app nor IPC. Resolves when the
 * handler calls `done`; rejects with an `AbortError` when `signal` aborts.
 */
export function runHiddenFrame(html: string, opts: FrameOptions): Promise<void> {
	return runFrameAt(
		async (doc) => artifactUrl(await invoke<string>('artifact_register', { html: doc })),
		html,
		opts
	);
}
