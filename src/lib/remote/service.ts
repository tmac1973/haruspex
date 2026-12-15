/**
 * Brings the remote server's actual state in line with what Settings says.
 *
 * Called at startup and whenever the relevant settings change. Idempotent by
 * design: Rust compares the running configuration against the requested one
 * and does nothing if they match, so a settings write that touched something
 * unrelated does not drop live guests mid-answer.
 *
 * Rust also starts the server from the saved settings when the app starts
 * (`remote::start_from_settings`), so guests are served with no window open;
 * this call then finds it running and changes nothing.
 */

import { getSettings } from '#lib/stores/settings.ts';
import { logDebug } from '#lib/debugLog.ts';
import { getRemoteToken, remoteToken } from '#lib/stores/remoteSecrets.ts';

import {
	generateRemoteToken,
	linkHostName,
	startRemoteServer,
	stopRemoteServer,
	type RemoteStatus
} from '#lib/remote/api.ts';
import { startGuestActivity } from '#lib/remote/activityEvents.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { errMessage } from '#lib/utils/error.ts';

export async function syncRemoteServer(): Promise<RemoteStatus | null> {
	const settings = getSettings();

	if (!settings.remoteAccessEnabled) {
		try {
			return await stopRemoteServer();
		} catch (error) {
			logDebug('remote', `could not stop the remote server: ${errMessage(error)}`);
			return null;
		}
	}

	// Minted on first enable rather than at install time: a token that exists
	// before anyone asked for remote access is a secret with no owner.
	let token = await getRemoteToken();
	if (!token) {
		token = generateRemoteToken();
		await remoteToken.save(token);
	}

	try {
		// Rust runs the guests' turns. This window only shows what they do,
		// and listens before the port opens so it sees the first one.
		// A browser has no window events: its panel lists who is here.
		if (isTauriRuntime()) await startGuestActivity();
		// Served on Remote control's port, on every network while it's on.
		const status = await startRemoteServer({
			token,
			access: {
				mode: settings.remoteAccessMode,
				trustedHosts: settings.remoteAccessTrustedHosts,
				extraHost: linkHostName(settings.remoteAccessLinkHost),
				// Guests have no settings to change.
				trustedSettings: false
			}
		});
		logDebug('remote', `serving on port ${status.port}`);
		return status;
	} catch (error) {
		// A port already in use is the likely case, and it must not take the
		// app down with it — remote access simply stays off until it is fixed.
		logDebug('remote', `could not start the remote server: ${errMessage(error)}`);
		return null;
	}
}
