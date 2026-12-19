/**
 * The 3D models job's judge in the main window. While this window is open,
 * a run asks it (`core://model-judge-request`) instead of starting a
 * headless browser, so the job runs on a machine with no Chromium-family
 * browser (`src-tauri/src/host_tools/check3d/window_judge.rs`).
 *
 * It judges as the headless page does (`judgeSerialized`), reading the run's
 * folder and building in this window's hidden frame, as `check_3d` does
 * here. It only reads.
 */
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import type { UnlistenFn } from '@tauri-apps/api/event';
import type { LoadIo } from '3d_model_checker_core/three/load';
import { rpc } from '#lib/ipc/rpc.ts';
import { readViewerBytes } from '#lib/editor/viewerFile.ts';
import { judgeSerialized, type JudgeRunInput } from '#lib/sandbox/check3dRunner.ts';
import { runHiddenFrame } from '#lib/sandbox/hiddenFrame.ts';
import { errMessage } from '#lib/utils/error.ts';

export interface JudgeRequest {
	requestId: string;
	input: JudgeRunInput;
	/** The run's working folder. */
	cwd: string;
}

/** The run's files, read from its folder, and this window's frame. */
export function windowJudgeIo(cwd: string): LoadIo {
	return {
		read: async (path) => Array.from(await readViewerBytes(cwd, path)),
		cwd,
		runFrame: runHiddenFrame
	};
}

/** Judgements running here, so a stopped run can stop one. */
const running = new Map<string, AbortController>();

/** Judge `req` and send the verdict back. */
export async function answerJudgeRequest(
	req: JudgeRequest,
	io: LoadIo = windowJudgeIo(req.cwd)
): Promise<void> {
	const abort = new AbortController();
	running.set(req.requestId, abort);
	try {
		const verdict = await judgeSerialized(req.input, io, abort.signal);
		if (abort.signal.aborted) return;
		await rpc.model_judge_reply({ requestId: req.requestId, verdict });
	} catch (e) {
		console.warn('3D judge: the verdict could not be sent back:', errMessage(e));
	} finally {
		running.delete(req.requestId);
	}
}

/** Listen on this window for judgements. Before `core_attach_webview`. */
export async function listenForJudgements(): Promise<UnlistenFn[]> {
	const here = getCurrentWebviewWindow();
	return Promise.all([
		here.listen<JudgeRequest>('core://model-judge-request', (ev) => {
			void answerJudgeRequest(ev.payload);
		}),
		here.listen<{ requestId: string }>('core://model-judge-cancel', (ev) => {
			running.get(ev.payload.requestId)?.abort();
			running.delete(ev.payload.requestId);
		})
	]);
}
