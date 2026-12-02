// Camera and camera-alert settings mutations.

import { clampInt } from '#lib/utils/clampInt.ts';
import type { CameraConfig } from '#lib/ipc/gen/CameraConfig.ts';
import {
	normalizeAlertConfig,
	normalizeCameraAlerts,
	type CameraAlertsSettings
} from '#lib/camera/alertConfig.ts';
import { commit, getSettings } from '#lib/stores/settings/state.ts';

export function setCameras(cameras: CameraConfig[]): void {
	commit({
		...getSettings(),
		cameras: cameras.map((c) => ({ ...c, alerts: normalizeAlertConfig(c.alerts) }))
	});
}

/** Where camera alert emails go; addresses are cleaned and kept to five. */
export function getCameraAlerts(): CameraAlertsSettings {
	return getSettings().cameraAlerts;
}

export function setCameraAlerts(value: CameraAlertsSettings): void {
	commit({ ...getSettings(), cameraAlerts: normalizeCameraAlerts(value) });
}

/** Replace the servers marked as the user's own for camera use. */
export function setCameraTrustedServers(urls: string[]): void {
	commit({ ...getSettings(), cameraTrustedServers: urls });
}

/** Days the ambient log keeps an entry, 1 to 365; anything not a number keeps the current value. */
export function setCameraEventRetentionDays(days: number): void {
	if (!Number.isFinite(days)) return;
	commit({ ...getSettings(), cameraEventRetentionDays: clampInt(days, 1, 365, Math.round) });
}
