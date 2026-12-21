import { beforeEach, describe, expect, it, vi } from 'vitest';

const previewSnapshot = vi.fn();
const previewConsole = vi.fn();
const previewAct = vi.fn();
vi.mock('#lib/ipc/rpc.ts', () => ({
	rpc: {
		preview_snapshot: (...a: unknown[]) => previewSnapshot(...a),
		preview_console: (...a: unknown[]) => previewConsole(...a),
		preview_act: (...a: unknown[]) => previewAct(...a)
	}
}));

import {
	executePreviewAct,
	executePreviewConsole,
	executePreviewRead,
	executePreviewScreenshot,
	formatConsole,
	pageAction
} from './preview';
import { getToolSchemas } from './index';

const ctx = () => ({
	codeSessionId: 's1' as string | undefined,
	wslDistro: null as string | null,
	pendingImages: [] as { path: string; dataUrl: string }[]
});
const PNG = 'data:image/png;base64,AAAA';

beforeEach(() => {
	vi.clearAllMocks();
	previewSnapshot.mockResolvedValue({ dataUrl: PNG, width: 390, height: 700 });
});

describe('preview_screenshot', () => {
	it("hands the model the session's window picture and shows it", async () => {
		const c = ctx();
		const out = await executePreviewScreenshot(c);
		expect(previewSnapshot).toHaveBeenCalledWith({ sessionId: 's1' });
		expect(c.pendingImages).toEqual([{ path: 'preview.png', dataUrl: PNG }]);
		expect(out.thumbDataUrl).toBe(PNG);
		expect(out.result).toContain('390×700');
	});

	it('refuses outside a Code session, in WSL, or with too many pictures waiting', async () => {
		expect(
			(await executePreviewScreenshot({ ...ctx(), codeSessionId: undefined })).result
		).toContain('Code sessions only');
		expect((await executePreviewScreenshot({ ...ctx(), wslDistro: 'Ubuntu' })).result).toContain(
			'WSL'
		);
		const full = ctx();
		for (let i = 0; i < 6; i++) full.pendingImages.push({ path: `${i}.png`, dataUrl: PNG });
		expect((await executePreviewScreenshot(full)).result).toContain('Too many images');
		expect(previewSnapshot).not.toHaveBeenCalled();
	});

	it("passes on Rust's reason, such as no window", async () => {
		previewSnapshot.mockRejectedValue('No preview window is open for this session');
		const c = ctx();
		expect((await executePreviewScreenshot(c)).result).toContain('No preview window is open');
		expect(c.pendingImages).toEqual([]);
	});
});

describe('preview_console', () => {
	it('lists what the page logged since it last loaded', async () => {
		previewConsole.mockResolvedValue({
			page: 'site/index.html',
			loads: 2,
			entries: [
				{ level: 'error', text: 'Uncaught TypeError: x is undefined' },
				{ level: 'warn', text: 'careful' }
			],
			dropped: 3
		});
		const out = (await executePreviewConsole(ctx())).result;
		expect(previewConsole).toHaveBeenCalledWith({ sessionId: 's1' });
		expect(out).toBe(
			'Console of site/index.html since it last loaded (load 2):\n' +
				'[error] Uncaught TypeError: x is undefined\n' +
				'[warn] careful\n' +
				'(3 more lines not kept)'
		);
	});

	it('says when nothing was logged, or nothing has loaded', () => {
		expect(formatConsole({ page: 'a.html', loads: 1, entries: [], dropped: 0 })).toContain(
			'nothing logged'
		);
		expect(formatConsole({ page: '', loads: 0, entries: [], dropped: 0 })).toContain(
			'No page has loaded'
		);
	});
});

describe('offering', () => {
	const names = (visionSupported: boolean) =>
		getToolSchemas({ hasWorkingDir: true, codeMode: true, visionSupported }).map(
			(t) => t.function.name
		);

	it('offers the picture only to a model that can see it', () => {
		expect(names(true)).toEqual(expect.arrayContaining(['preview_screenshot', 'preview_console']));
		expect(names(false)).not.toContain('preview_screenshot');
		expect(names(false)).toContain('preview_console');
	});
});

describe('preview_read and preview_act', () => {
	it("reads the page's text through the window", async () => {
		previewAct.mockResolvedValue({ text: 'Page site/index.html\n[e1] button "Buy"', page: null });
		const out = await executePreviewRead(ctx());
		expect(previewAct).toHaveBeenCalledWith({ sessionId: 's1', action: { action: 'read' } });
		expect(out.result).toContain('[e1] button "Buy"');
	});

	it('sends only the fields the model gave, and names the page it went to', async () => {
		previewAct.mockResolvedValue({ text: 'Clicked link "Next".', page: 'site/next.html' });
		const out = await executePreviewAct({ action: 'click', ref: '[e2]', to: 5 }, ctx());
		expect(previewAct).toHaveBeenCalledWith({
			sessionId: 's1',
			action: { action: 'click', ref: 'e2' }
		});
		expect(out.result).toBe('Clicked link "Next".\nThe preview window is now on site/next.html.');
		expect(pageAction({ action: 'type', ref: 'e1', text: 42, submit: true })).toEqual({
			action: 'type',
			ref: 'e1',
			text: '42',
			submit: true
		});
	});

	it("refuses an unknown action, and passes on the page's own refusal", async () => {
		const bad = await executePreviewAct({ action: 'drag' }, ctx());
		expect(bad.result).toContain('click, type, press, select, scroll');
		expect(previewAct).not.toHaveBeenCalled();
		previewAct.mockRejectedValue(
			'No element e9 on the page now: call preview_read for fresh refs.'
		);
		const gone = await executePreviewAct({ action: 'click', ref: 'e9' }, ctx());
		expect(gone.result).toContain('No element e9');
		const wsl = await executePreviewRead({ ...ctx(), wslDistro: 'Ubuntu' });
		expect(wsl.result).toContain('WSL');
	});

	it('registers both, with the actions the bridge knows', () => {
		const schemas = getToolSchemas({ hasWorkingDir: true, codeMode: true, visionSupported: true });
		const act = schemas.find((s) => s.function.name === 'preview_act');
		expect(schemas.some((s) => s.function.name === 'preview_read')).toBe(true);
		const props = act?.function.parameters as { properties: { action: { enum: string[] } } };
		expect(props.properties.action.enum).toEqual(['click', 'type', 'press', 'select', 'scroll']);
	});
});
