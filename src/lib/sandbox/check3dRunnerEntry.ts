/**
 * The entry of `static/helpers/check3d-runner.js`
 * (`scripts/build-check3d-runner.mjs`): puts `check3dRunner.ts` on `window`
 * for the app's headless page, which waits for `__hxCheck3dReady`.
 */
import {
	runCheck3dHeadless,
	runJudgeHeadless,
	type Check3dRunOptions,
	type JudgeRunInput,
	type SerializedVerdict
} from '#lib/sandbox/check3dRunner.ts';
import type { Check3dReply } from '3d_model_checker_core/three/call';

declare global {
	interface Window {
		__hxCheck3d?: (args: Record<string, unknown>, opts: Check3dRunOptions) => Promise<Check3dReply>;
		__hxCheck3dReady?: boolean;
		__hxJudgeModel?: (
			input: JudgeRunInput,
			opts: { cwd: string | null }
		) => Promise<SerializedVerdict | { error: string }>;
	}
}

window.__hxCheck3d = (args, opts) => runCheck3dHeadless(args, opts);
window.__hxJudgeModel = (input, opts) => runJudgeHeadless(input, opts);
window.__hxCheck3dReady = true;
