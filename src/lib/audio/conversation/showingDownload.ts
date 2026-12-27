import { listenDownloadProgress } from '#lib/models/progress.ts';

/** The downloads that a conversation's start can make; another one may run at the same time. */
const OURS = /speech|turn detector|conversation voice/i;

/** Run `work`, telling `on` when it downloads something and when it is done. */
export async function showingDownload<T>(
	work: () => Promise<T>,
	on: (downloading: boolean) => void
): Promise<T> {
	const stop = await listenDownloadProgress((p) => {
		if (OURS.test(p.stage)) on(true);
	}).catch(() => () => {});
	try {
		return await work();
	} finally {
		stop();
		on(false);
	}
}
