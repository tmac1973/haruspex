/**
 * A Code session's files for a browser, read through the computer the
 * session runs on. A window has them itself: an editor and a file manager.
 */
import { callRpc, isTauriRuntime } from '#lib/ipc/transport.ts';
import type { CodeFolderListing } from '#lib/ipc/gen/CodeFolderListing.ts';
import type { CodeSessionView } from '#lib/code/sessionView.ts';

export function hostFiles(sessionId: string): Pick<CodeSessionView, 'readFile' | 'files'> {
	if (isTauriRuntime()) return {};
	return {
		readFile: (path) => callRpc('code_session_read_file', { sessionId, path }),
		files: {
			list: (path, showHidden) =>
				callRpc<CodeFolderListing>('code_session_list_files', { sessionId, path, showHidden }),
			downloadUrl: (path) =>
				`/api/v1/code-session/${encodeURIComponent(sessionId)}/download?path=${encodeURIComponent(path)}`
		}
	};
}
