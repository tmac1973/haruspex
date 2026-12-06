/**
 * Files from a browser (Remote control): it has no Open dialog that names a
 * path on this computer, so it picks files with `<input type="file">` and
 * sends their bytes to core's `/api/v1/upload/{kind}`.
 */

/**
 * Upload kinds the desktop app takes (`owner::AppUploads`). `staged` keeps a
 * file for a host command to read next, by the id it returns.
 */
export type UploadKind = 'notebook-file' | 'notebook-sheets' | 'staged';

/**
 * Let the user pick files from this browser's computer. An empty list when
 * they cancel.
 */
export function pickBrowserFiles(
	opts: { multiple?: boolean; accept?: string } = {}
): Promise<File[]> {
	return new Promise((resolve) => {
		const input = document.createElement('input');
		input.type = 'file';
		input.multiple = opts.multiple ?? false;
		if (opts.accept) input.accept = opts.accept;
		input.style.display = 'none';
		const done = (files: File[]) => {
			input.remove();
			resolve(files);
		};
		input.addEventListener('change', () => done([...(input.files ?? [])]));
		input.addEventListener('cancel', () => done([]));
		document.body.appendChild(input);
		input.click();
	});
}

/** Send `file` to core as `kind` and return what the desktop app made of it. */
export async function uploadFile<T>(kind: UploadKind, file: File): Promise<T> {
	const res = await fetch(`/api/v1/upload/${kind}`, {
		method: 'POST',
		credentials: 'same-origin',
		headers: {
			'X-Haruspex': '1',
			'X-Name': encodeURIComponent(file.name),
			'X-Mime': encodeURIComponent(file.type),
			'Content-Type': 'application/octet-stream'
		},
		body: file
	});
	if (!res.ok) {
		let message = `Upload of ${file.name} failed (${res.status})`;
		try {
			const body = (await res.json()) as { error?: string };
			if (body?.error) message = body.error;
		} catch {
			// not JSON: keep the status line
		}
		throw new Error(message);
	}
	return (await res.json()) as T;
}

/**
 * Keep `file` on the computer Haruspex runs on for a command that reads it
 * next (`owner/staging.rs`), and return the id that command takes.
 */
export async function stageFile(file: File): Promise<string> {
	const { id } = await uploadFile<{ id: string }>('staged', file);
	return id;
}
