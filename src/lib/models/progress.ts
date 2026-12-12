/**
 * Download progress, in the window and in a browser on Remote control.
 *
 * Rust reports each download twice: as a `download-progress` Tauri event to
 * the window, and as `downloadProgress` on core's event stream, which a
 * browser gets over `/api/v1/events` (owners only). Both carry the same
 * numbers and stage.
 */
import { listen } from '@tauri-apps/api/event';
import type { DownloadProgress } from '#lib/ipc/gen/DownloadProgress.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { registerCoreEventListener } from '#lib/stores/coreEventBridge.svelte.ts';
import { getSettings } from '#lib/stores/settings.ts';

/** Call `on` with each download's progress until the returned function is called. */
export async function listenDownloadProgress(
	on: (p: DownloadProgress) => void
): Promise<() => void> {
	if (isTauriRuntime()) return listen<DownloadProgress>('download-progress', (e) => on(e.payload));
	return registerCoreEventListener((event) => {
		if (event.type !== 'downloadProgress' || event.id === MCP_INSTALL_PROGRESS_ID) return;
		on({
			downloaded: Number(event.downloaded_bytes),
			total: Number(event.total_bytes),
			speed_bps: Number(event.speed_bps ?? 0),
			stage: event.stage || 'Downloading'
		});
	});
}

/**
 * The id an MCP server install's progress carries on core's event stream
 * (`owner/mcp_rpc.rs`), so a model's progress bar leaves it alone.
 */
const MCP_INSTALL_PROGRESS_ID = 'mcp-install';

/** An MCP server install's progress, in the window and in a browser. */
export async function listenMcpInstallProgress(
	on: (p: DownloadProgress) => void
): Promise<() => void> {
	if (isTauriRuntime()) {
		return listen<DownloadProgress>('mcp-install-progress', (e) => on(e.payload));
	}
	return registerCoreEventListener((event) => {
		if (event.type !== 'downloadProgress' || event.id !== MCP_INSTALL_PROGRESS_ID) return;
		on({
			downloaded: Number(event.downloaded_bytes),
			total: Number(event.total_bytes),
			speed_bps: Number(event.speed_bps ?? 0),
			stage: event.stage || 'Installing'
		});
	});
}

/**
 * The proxy a download goes through, for the window to hand Rust. A browser
 * sends none: the host uses Settings → Network's proxy as stored.
 */
export function downloadProxyArg(): { proxy?: unknown } {
	return isTauriRuntime() ? { proxy: getSettings().proxy } : {};
}
