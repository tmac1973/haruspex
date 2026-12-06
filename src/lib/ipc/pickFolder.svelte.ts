/**
 * Pick a folder on the computer Haruspex runs on. The desktop window has the
 * system's dialog; a browser (Remote control) has none, so it gets
 * `HostFolderPickerModal`, which walks the host's folders through
 * `rpc.host_folder_list`.
 */
import { open } from '@tauri-apps/plugin-dialog';
import { isTauriRuntime } from '#lib/ipc/transport.ts';

export interface PickFolderOptions {
	title?: string;
	/** Where to start. */
	defaultPath?: string;
}

let request = $state<PickFolderOptions | null>(null);
let resolveRequest: ((path: string | null) => void) | null = null;

/** The browser picker's open request, or null while it is closed. */
export function hostPickerRequest(): PickFolderOptions | null {
	return request;
}

/** Close the browser picker with the chosen folder, or null for Cancel. */
export function finishHostPicker(path: string | null): void {
	const resolve = resolveRequest;
	request = null;
	resolveRequest = null;
	resolve?.(path);
}

/** The chosen folder's path, or null when the user cancels. */
export async function pickFolder(opts: PickFolderOptions = {}): Promise<string | null> {
	if (isTauriRuntime()) {
		const picked = await open({
			directory: true,
			multiple: false,
			title: opts.title,
			defaultPath: opts.defaultPath
		});
		return typeof picked === 'string' ? picked : null;
	}
	// One picker at a time: a second request cancels the first.
	finishHostPicker(null);
	return new Promise((resolve) => {
		resolveRequest = resolve;
		request = { ...opts };
	});
}
