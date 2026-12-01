/**
 * The servers this computer runs for itself: the local model server
 * (Settings → Inference → Server) and the bundled image engine. Main window
 * only: it holds their state.
 */
import { invoke } from '@tauri-apps/api/core';
import type { ImageEngineStatus } from '#lib/ipc/gen/ImageEngineStatus.ts';
import type { ServersOp } from '#lib/engine/types.ts';
import {
	getServerState,
	localServerRunning,
	startActiveModel,
	stopServerNow
} from '#lib/stores/llamaServer.svelte.ts';
import { getSettings } from '#lib/stores/settings.ts';

/** The local model server as `inference.server` answers it. */
function localServer() {
	const s = getServerState();
	const path = s.localModelPath ?? null;
	return {
		mode: getSettings().inferenceBackend.mode,
		status: s.localStatus ?? (s.status === 'remote' ? 'stopped' : s.status),
		model: path ? (path.split(/[\\/]/).pop() ?? path) : null,
		error: s.errorMessage ?? null
	};
}

export async function dispatchServers(op: ServersOp): Promise<unknown> {
	switch (op.type) {
		case 'inference.server':
			return localServer();
		case 'inference.start': {
			if (getSettings().inferenceBackend.mode !== 'local') {
				throw new Error(
					'Settings → Inference uses a remote server: patch inferenceBackend.mode to "local" first'
				);
			}
			const path = await startActiveModel();
			if (!path) throw new Error('no local model is installed: see Settings → Inference');
			return { starting: true, model: path.split(/[\\/]/).pop() ?? path };
		}
		case 'inference.stop': {
			const running = localServerRunning();
			await stopServerNow();
			return { stopped: running };
		}
		case 'imageEngine.stop': {
			const before = await invoke<ImageEngineStatus>('image_engine_status');
			const running = before.status.type !== 'Stopped';
			await invoke('image_engine_stop');
			return { stopped: running };
		}
		default:
			throw new Error(`unknown operation ${(op as { type?: string }).type}`);
	}
}
