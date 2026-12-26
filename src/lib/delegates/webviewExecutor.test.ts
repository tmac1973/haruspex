import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import type { ToolContext, ToolExecOutput } from '#lib/agent/tools/index.ts';

type Handler = (event: { payload: unknown }) => void;

const mocks = vi.hoisted(() => ({
	handlers: new Map<string, (event: { payload: unknown }) => void>(),
	order: [] as string[],
	reply: vi.fn(),
	progress: vi.fn(),
	interactionReply: vi.fn(),
	approval: vi.fn(),
	askUserQuestion: vi.fn(),
	executeTool: vi.fn(),
	recordArtifacts: vi.fn()
}));

vi.mock('@tauri-apps/api/webviewWindow', () => ({
	getCurrentWebviewWindow: () => ({
		listen: (event: string, handler: Handler) => {
			mocks.order.push(`listen ${event}`);
			mocks.handlers.set(event, handler);
			return Promise.resolve(() => mocks.handlers.delete(event));
		}
	})
}));
vi.mock('#lib/ipc/rpc.ts', () => ({
	rpc: {
		core_external_tool_reply: mocks.reply,
		core_external_tool_progress: mocks.progress,
		core_interaction_reply: mocks.interactionReply
	}
}));
vi.mock('#lib/agent/tools/index.ts', () => ({ executeTool: mocks.executeTool }));
vi.mock('#lib/delegates/approvalRouter.ts', () => ({
	routeCoreApproval: mocks.approval,
	routeCoreCheckpoint: vi.fn(),
	routeCoreFileConflict: vi.fn(),
	routeCoreReviewEditor: vi.fn()
}));
vi.mock('#lib/stores/chat/coreStepArtifacts.ts', () => ({
	recordExternalStepArtifacts: mocks.recordArtifacts
}));
vi.mock('#lib/stores/session.svelte.ts', () => ({ getWorkingDirFor: () => '/chat-folder' }));
vi.mock('#lib/stores/userQuestion.svelte.ts', () => ({
	askUserQuestion: mocks.askUserQuestion
}));

import { beginHostedTurn } from './hostedTools.ts';
import { disposeWebviewExecutor, initWebviewExecutor, jobRunOf } from './webviewExecutor.ts';

const REQUEST = 'core://external-tool-request';
const CANCEL = 'core://external-tool-cancel';

/** Send the window a request, as core does, and wait for its reply. */
async function request(payload: Record<string, unknown>): Promise<Record<string, unknown>> {
	mocks.handlers.get(REQUEST)?.({ payload });
	await vi.waitFor(() => expect(mocks.reply).toHaveBeenCalled());
	return mocks.reply.mock.calls.at(-1)?.[0] as Record<string, unknown>;
}

function ran(): { name: string; args: Record<string, unknown>; ctx: ToolContext } {
	const [name, args, ctx] = mocks.executeTool.mock.calls.at(-1) as [
		string,
		Record<string, unknown>,
		ToolContext
	];
	return { name, args, ctx };
}

beforeEach(async () => {
	vi.mocked(invoke)
		.mockReset()
		.mockImplementation((command: string) => {
			mocks.order.push(`invoke ${command}`);
			return Promise.resolve();
		});
	mocks.reply.mockReset().mockResolvedValue(true);
	mocks.progress.mockReset().mockResolvedValue(true);
	mocks.interactionReply.mockReset().mockResolvedValue(true);
	mocks.approval.mockReset().mockResolvedValue('approved');
	mocks.executeTool.mockReset().mockResolvedValue({ result: 'done' } satisfies ToolExecOutput);
	mocks.recordArtifacts.mockReset();
	mocks.order.length = 0;
	await initWebviewExecutor();
});

afterEach(() => disposeWebviewExecutor());

describe('initWebviewExecutor', () => {
	it('tells core this window is here only once it is listening', () => {
		expect(mocks.order.at(-1)).toBe('invoke core_attach_webview');
		const listened = mocks.order.filter((step) => step.startsWith('listen'));
		// Tools, prompts, and the 3D judge (`windowJudge.ts`), each with its cancel.
		expect(listened).toHaveLength(6);
		expect(listened.join(' ')).toContain('core://model-judge-request');
	});
});

describe('a tool request from a turn this window did not start', () => {
	it('runs in the folder core names, which the tool never sees as an argument', async () => {
		const reply = await request({
			requestId: 'r1',
			sessionId: 'remote-1',
			toolName: 'fs_write_document',
			args: { path: 'report.docx', __haruspex_workdir: '/jobs/report' }
		});

		const call = ran();
		expect(call.name).toBe('fs_write_document');
		expect(call.args).toEqual({ path: 'report.docx' });
		expect(call.ctx.workingDir).toBe('/jobs/report');
		expect(reply).toMatchObject({ requestId: 'r1', ok: true, content: 'done' });
	});

	it('keeps a job run’s files under the run', async () => {
		await request({
			requestId: 'r3',
			sessionId: 'job-72-run-4132',
			toolName: 'check_3d',
			args: { path: 'crate.js', __haruspex_workdir: '/jobs/models' }
		});
		expect(ran().ctx.jobRunId).toBe(4132);
		expect(ran().ctx.workingDir).toBe('/jobs/models');
		expect(jobRunOf('job-3')).toBeUndefined();
		expect(jobRunOf('c1')).toBeUndefined();
	});

	it("hands the tool the turn's attachments, which it never sees as an argument", async () => {
		await request({
			requestId: 'r4',
			sessionId: 'remote-2',
			toolName: 'upscale_image',
			args: {
				image: 'attached',
				__haruspex_attached: { images: ['data:image/jpeg;base64,AAAA'], audio: ['abc'] }
			}
		});
		const call = ran();
		expect(call.args).toEqual({ image: 'attached' });
		expect(call.ctx.userImages).toEqual(['data:image/jpeg;base64,AAAA']);
		expect(call.ctx.userAudio).toEqual(['abc']);
	});

	it('ignores attachments that are not lists of strings', async () => {
		await request({
			requestId: 'r5',
			sessionId: 'remote-3',
			toolName: 'upscale_image',
			args: { __haruspex_attached: { images: [42], audio: 'abc' } }
		});
		expect(ran().ctx.userImages).toBeUndefined();
		expect(ran().ctx.userAudio).toBeUndefined();
	});

	it('falls back to the conversation folder when core names none', async () => {
		await request({ requestId: 'r2', sessionId: 'c1', toolName: 'generate_image', args: {} });
		expect(ran().ctx.workingDir).toBe('/chat-folder');
	});
});

describe('a tool request from a turn this window started', () => {
	it.each([
		['code-1', 'code-1'],
		['code-1#subtask-0123456789ab', 'code-1']
	])('of session %s asks its user as %s', async (sessionId, asker) => {
		await request({ requestId: 'r8', sessionId, toolName: 'show_preview', args: {} });
		expect(ran().ctx.turnSessionId).toBe(asker);
	});

	it('runs with the context the turn registered', async () => {
		const end = beginHostedTurn('code-1', {
			workingDir: '/repo',
			codeMode: true,
			shellMode: false,
			codeSessionId: 'code-1',
			codeReadOnly: true,
			codeAutoApprove: false,
			interactive: true,
			deepResearch: false,
			filesWrittenThisTurn: new Set()
		});
		await request({
			requestId: 'r3',
			sessionId: 'code-1',
			toolName: 'show_preview',
			args: { path: 'index.html', __haruspex_workdir: '/somewhere/else' }
		});
		end();

		const { ctx } = ran();
		expect(ctx).toMatchObject({
			workingDir: '/repo',
			codeMode: true,
			codeSessionId: 'code-1',
			codeReadOnly: true
		});
	});

	it("hands core the pictures the tool gave the model, apart from the step's own", async () => {
		mocks.executeTool.mockImplementation(
			(_name: string, _args: unknown, ctx: ToolContext): Promise<ToolExecOutput> => {
				ctx.pendingImages.push({ path: 'camera Porch', dataUrl: 'data:image/jpeg;base64,AA' });
				return Promise.resolve({ result: 'Looked.', thumbDataUrl: 'data:image/png;base64,BB' });
			}
		);
		const reply = await request({
			requestId: 'r4',
			sessionId: 'c1',
			toolName: 'camera_look',
			args: {}
		});

		expect(reply.modelImages).toEqual([
			{ label: 'camera Porch', dataUrl: 'data:image/jpeg;base64,AA' }
		]);
		expect(reply.images).toEqual(['data:image/png;base64,BB']);
	});

	it("hands core a background task's card, so every client shows it", async () => {
		const chart = { kind: 'html' as const, html: '<p>chart</p>' };
		mocks.executeTool.mockResolvedValue({
			result: 'Started in the background (task image-1).',
			artifacts: [{ kind: 'task', taskId: 'image-1', label: 'Drawing a lighthouse' }, chart]
		} satisfies ToolExecOutput);
		const reply = await request({
			requestId: 'r5',
			sessionId: 'c1',
			toolName: 'generate_image',
			args: { background: true }
		});

		expect(reply.task).toEqual({ taskId: 'image-1', label: 'Drawing a lighthouse' });
		// Only what core can't carry stays with this window.
		expect(mocks.recordArtifacts).toHaveBeenCalledWith('generate_image', [chart]);
	});

	it("sends the tool's progress lines to core, for the step in every client", async () => {
		mocks.executeTool.mockImplementation(
			(_name: string, _args: unknown, ctx: ToolContext): Promise<ToolExecOutput> => {
				ctx.onProgress?.('Drawing, step 3 of 8… 12 s');
				return Promise.resolve({ result: 'Image ready' });
			}
		);
		await request({ requestId: 'r7', sessionId: 'c1', toolName: 'generate_image', args: {} });

		expect(mocks.progress).toHaveBeenCalledWith({
			requestId: 'r7',
			line: 'Drawing, step 3 of 8… 12 s'
		});
	});

	it('sends no task when the tool started none', async () => {
		const reply = await request({ requestId: 'r6', sessionId: 'c1', toolName: 'x', args: {} });

		expect(reply).not.toHaveProperty('task');
		expect(mocks.recordArtifacts).not.toHaveBeenCalled();
	});
});

describe('a tool that fails or is stopped', () => {
	it("reports a tool error as not ok, with the tool's own words", async () => {
		mocks.executeTool.mockResolvedValue({ result: 'Error: no such camera' });
		const reply = await request({ requestId: 'r5', sessionId: 'c1', toolName: 'x', args: {} });
		expect(reply).toMatchObject({ ok: false, content: 'Error: no such camera' });
	});

	it('reports a throw instead of leaving core waiting', async () => {
		mocks.executeTool.mockRejectedValue(new Error('renderer crashed'));
		const reply = await request({ requestId: 'r6', sessionId: 'c1', toolName: 'x', args: {} });
		expect(reply).toMatchObject({ ok: false, content: 'renderer crashed' });
	});

	it('tells core to stop the turn when the user closed a question the tool asked', async () => {
		const call = { sessionId: 'c1', toolName: 'mcp__a__plan', args: {} };
		mocks.executeTool.mockImplementation((_name, _args, ctx: ToolContext) => {
			ctx.stopTurn?.();
			throw new DOMException('Aborted', 'AbortError');
		});
		expect(await request({ requestId: 'r1', ...call })).toMatchObject({
			ok: false,
			stopTurn: true
		});

		mocks.reply.mockClear();
		mocks.executeTool.mockRejectedValue(new DOMException('Aborted', 'AbortError'));
		expect(await request({ requestId: 'r2', ...call })).toEqual({
			requestId: 'r2',
			ok: false,
			content: 'AbortError: Aborted'
		});
	});

	it('aborts the running tool when core cancels the request', async () => {
		let signal: AbortSignal | undefined;
		let finish: (out: ToolExecOutput) => void = () => {};
		mocks.executeTool.mockImplementation((_n: string, _a: unknown, ctx: ToolContext) => {
			signal = ctx.signal;
			return new Promise<ToolExecOutput>((resolve) => (finish = resolve));
		});
		mocks.handlers.get(REQUEST)?.({
			payload: { requestId: 'r7', sessionId: 'c1', toolName: 'video_render', args: {} }
		});
		await vi.waitFor(() => expect(signal).toBeDefined());

		mocks.handlers.get(CANCEL)?.({ payload: { requestId: 'another' } });
		expect(signal?.aborted).toBe(false);
		mocks.handlers.get(CANCEL)?.({ payload: { requestId: 'r7' } });
		expect(signal?.aborted).toBe(true);
		finish({ result: 'stopped' });
	});
});

describe('a prompt core asks this window to show', () => {
	const ASK = 'core://interaction-request';
	const WITHDRAW = 'core://interaction-cancel';
	const approval = { requestId: 'p1', kind: 'request_approval', payload: { kind: 'command' } };

	it("sends back the user's answer", async () => {
		mocks.handlers.get(ASK)?.({ payload: approval });
		await vi.waitFor(() => expect(mocks.interactionReply).toHaveBeenCalled());
		expect(mocks.interactionReply).toHaveBeenCalledWith({
			requestId: 'p1',
			ok: true,
			payload: 'approved'
		});
	});

	it('shows a question with its options, and sends back the answer as text', async () => {
		mocks.askUserQuestion.mockResolvedValueOnce({ kind: 'freeText', text: 'Drop phase 02' });
		const question = {
			requestId: 'q1',
			kind: 'ask_user',
			payload: { session_id: 's', question: 'Approve?', options: ['Approve'], multi_select: false }
		};
		mocks.handlers.get(ASK)?.({ payload: question });
		await vi.waitFor(() => expect(mocks.interactionReply).toHaveBeenCalled());
		expect(mocks.askUserQuestion.mock.calls[0][0]).toEqual({
			question: 'Approve?',
			options: [{ label: 'Approve' }],
			chatId: 's'
		});
		expect(mocks.interactionReply).toHaveBeenCalledWith({
			requestId: 'q1',
			ok: true,
			payload: { answer: 'Drop phase 02' }
		});
	});

	it('takes the prompt down when core withdraws it, and sends no answer', async () => {
		let signal: AbortSignal | undefined;
		mocks.approval.mockImplementation(
			(_payload: unknown, s: AbortSignal) =>
				new Promise((resolve) => {
					signal = s;
					s.addEventListener('abort', () => resolve({ denied: { reason: 'withdrawn' } }));
				})
		);
		mocks.handlers.get(ASK)?.({ payload: approval });
		await vi.waitFor(() => expect(signal).toBeDefined());

		mocks.handlers.get(WITHDRAW)?.({ payload: { requestId: 'another' } });
		expect(signal?.aborted).toBe(false);
		mocks.handlers.get(WITHDRAW)?.({ payload: { requestId: 'p1' } });
		expect(signal?.aborted).toBe(true);
		await Promise.resolve();
		await Promise.resolve();
		expect(mocks.interactionReply).not.toHaveBeenCalled();
	});

	it('tells core when the prompt cannot be shown', async () => {
		mocks.handlers.get(ASK)?.({
			payload: { requestId: 'p2', kind: 'no_such_prompt', payload: {} }
		});
		await vi.waitFor(() => expect(mocks.interactionReply).toHaveBeenCalled());
		expect(mocks.interactionReply.mock.calls[0][0]).toMatchObject({
			requestId: 'p2',
			ok: false,
			error: "Unsupported interaction kind 'no_such_prompt'"
		});
	});
});
