import { describe, it, expect, vi, beforeEach } from 'vitest';

const mocks = vi.hoisted(() => ({
	reply: vi.fn(),
	judge: vi.fn(),
	read: vi.fn()
}));

vi.mock('@tauri-apps/api/webviewWindow', () => ({ getCurrentWebviewWindow: vi.fn() }));
vi.mock('#lib/ipc/rpc.ts', () => ({ rpc: { model_judge_reply: mocks.reply } }));
vi.mock('#lib/sandbox/check3dRunner.ts', () => ({ judgeSerialized: mocks.judge }));
vi.mock('#lib/editor/viewerFile.ts', () => ({ readViewerBytes: mocks.read }));
vi.mock('#lib/sandbox/hiddenFrame.ts', () => ({ runHiddenFrame: vi.fn() }));

import { answerJudgeRequest, windowJudgeIo, type JudgeRequest } from '#lib/sandbox/windowJudge.ts';

const req = (requestId = 'judge-1'): JudgeRequest => ({
	requestId,
	cwd: '/proj',
	input: {
		entry: {
			id: 'crate',
			title: 'Crate',
			description: 'A crate',
			heightM: 1,
			parts: [],
			clips: [],
			dir: 'assets/generated/model/crate/'
		},
		files: {
			dir: 'assets/generated/model/crate/',
			build: 'assets/generated/model/crate/build.js',
			anim: 'assets/generated/model/crate/anim.js',
			glb: 'assets/generated/model/crate/crate.glb',
			sheet: 'assets/generated/model/crate/sheet.png'
		},
		stage: 'create'
	} as unknown as JudgeRequest['input']
});

beforeEach(() => {
	mocks.reply.mockReset().mockResolvedValue(true);
	mocks.judge.mockReset();
	mocks.read.mockReset();
});

describe('judging in the main window', () => {
	it('sends the verdict back under the request id', async () => {
		const verdict = { done: true, problems: [], warnings: [], text: 'ok', glb: null };
		mocks.judge.mockResolvedValue(verdict);
		await answerJudgeRequest(req());
		expect(mocks.reply).toHaveBeenCalledWith({ requestId: 'judge-1', verdict });
	});

	it('reads the run’s files from its folder', async () => {
		mocks.read.mockResolvedValue(new Uint8Array([1, 2, 3]));
		const io = windowJudgeIo('/proj');
		expect(io.cwd).toBe('/proj');
		expect(await io.read('a/build.js')).toEqual([1, 2, 3]);
		expect(mocks.read).toHaveBeenCalledWith('/proj', 'a/build.js');
	});

	it('sends an error back as the verdict, so the run hears', async () => {
		mocks.judge.mockResolvedValue({ error: 'build() threw' });
		await answerJudgeRequest(req());
		expect(mocks.reply).toHaveBeenCalledWith({
			requestId: 'judge-1',
			verdict: { error: 'build() threw' }
		});
	});
});
