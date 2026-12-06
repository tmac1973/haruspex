import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);
const dl = vi.hoisted(() => ({ downloadUrl: vi.fn() }));
vi.mock('#lib/utils/download.ts', async (orig) => ({
	...(await orig<typeof import('#lib/utils/download.ts')>()),
	...dl
}));
const opened = vi.hoisted(() => ({
	openInBrowser: vi.fn<(url: string) => Promise<void>>(async () => {})
}));
vi.mock('#lib/utils/openInBrowser.ts', () => opened);

import { invoke } from '@tauri-apps/api/core';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { shareReports, type StoredReport } from '#lib/harnessFeedback/reports.ts';

const report = {
	origin: 'tool',
	tool: 'fetch_url',
	kind: 'missing_capability',
	what_happened: 'refused',
	expected: 'text',
	mode: 'chat',
	model: 'qwen',
	trace: [],
	recorded_at: '2026-10-26T17:00:00Z',
	app_version: '0.2.12',
	os: 'linux'
} as unknown as StoredReport;

afterEach(() => {
	__setTransportRuntimeForTest(null);
	vi.unstubAllGlobals();
	vi.clearAllMocks();
});

describe('sharing model feedback reports from a browser', () => {
	it('downloads the zip the desktop writes and opens the issue in a new tab', async () => {
		__setTransportRuntimeForTest('browser');
		const asked: string[] = [];
		vi.stubGlobal(
			'fetch',
			vi.fn(async (url: string, init: RequestInit) => {
				const cmd = url.split('/').pop() ?? '';
				asked.push(cmd);
				const body =
					cmd === 'agent_feedback_export_stage'
						? { id: 'z1.zip', name: 'haruspex-model-feedback-2026-10-26.zip', count: 1 }
						: JSON.parse(String(init.body)).lines;
				return new Response(JSON.stringify(body), { status: 200 });
			})
		);
		const result = await shareReports([report]);
		expect(asked).toEqual(['agent_feedback_export_stage', 'feedback_redact']);
		expect(dl.downloadUrl).toHaveBeenCalledWith(
			'/api/v1/media/staged/z1.zip',
			'haruspex-model-feedback-2026-10-26.zip'
		);
		expect(opened.openInBrowser.mock.calls[0][0]).toContain('github.com');
		expect(result.count).toBe(1);
		expect(invoke).not.toHaveBeenCalled();
	});
});
