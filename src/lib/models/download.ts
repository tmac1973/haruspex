import type { DownloadProgress } from '#lib/ipc/gen/DownloadProgress.ts';
import { callRpc } from '#lib/ipc/transport.ts';
import { downloadProxyArg, listenDownloadProgress } from '#lib/models/progress.ts';

/**
 * Download `modelId`, forwarding each progress report to `onProgress`
 * and tearing the listener down whether the download resolves or throws.
 * Returns the saved model path. Callers own their own progress-UI state —
 * seeding it, clearing it, and any post-download follow-up — so the Settings
 * catalog and the first-run wizard can keep their distinct success/error flows
 * while sharing the listener lifecycle that's easy to leak. In a browser on
 * Remote control the host downloads it (`owner/host_rpc.rs`).
 */
export async function downloadModelWithProgress(
	modelId: string,
	onProgress: (p: DownloadProgress) => void
): Promise<string> {
	const unlisten = await listenDownloadProgress(onProgress);
	try {
		// Model weights are our own egress: they follow the app proxy like every
		// other outbound request.
		return await callRpc<string>('download_model', { modelId, ...downloadProxyArg() });
	} finally {
		unlisten();
	}
}
