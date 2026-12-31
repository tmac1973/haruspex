import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/plugin-dialog', () => ({ save: vi.fn() }));
const dl = vi.hoisted(() => ({ downloadBytes: vi.fn() }));
vi.mock('#lib/utils/download.ts', async (orig) => ({
	...(await orig<typeof import('#lib/utils/download.ts')>()),
	...dl
}));

import { invoke } from '@tauri-apps/api/core';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { reportIssue } from '#lib/reportIssue.ts';

afterEach(() => {
	__setTransportRuntimeForTest(null);
	vi.unstubAllGlobals();
	vi.clearAllMocks();
});

const DIAGNOSTICS = {
	app_version: '9.9.9',
	os: 'linux',
	arch: 'x86_64',
	appimage: false,
	app_log: [],
	llama_log: [],
	speech_log: [],
	tts_log: [],
	crash_log: [],
	image_engine_log: [],
	comfy_log: [],
	search_stats: {
		session: { engines: [], globals: { cache_hits: 0, total_queries: 0, all_engines_failed: 0 } },
		lifetime: { engines: [], globals: {} }
	}
};

describe('reporting an issue from a browser', () => {
	it('downloads the diagnostics there and opens the issue in a new tab', async () => {
		__setTransportRuntimeForTest('browser');
		const asked = new Set<string>();
		vi.stubGlobal(
			'fetch',
			vi.fn(async (url: string, init: RequestInit) => {
				const cmd = url.split('/').pop() ?? '';
				asked.add(cmd);
				const body = cmd === 'get_diagnostics' ? DIAGNOSTICS : JSON.parse(String(init.body)).lines;
				return new Response(JSON.stringify(body ?? []), { status: 200 });
			})
		);
		const open = vi.fn();
		vi.stubGlobal('open', open);

		const saved = await reportIssue({ where: 'Code tab', error: 'boom' });

		expect(saved).toMatch(/^haruspex-diagnostics-.*\.md$/);
		expect(dl.downloadBytes).toHaveBeenCalledWith(
			expect.stringContaining('9.9.9'),
			saved,
			'text/markdown'
		);
		expect(asked).not.toContain('feedback_save_download');
		expect(asked).not.toContain('folder_open');
		const url = new URL(open.mock.calls[0][0]);
		expect(url.searchParams.get('title')).toBe('[Bug] Code tab: boom');
		expect(url.searchParams.get('what-happened')).toContain(`saved as ${saved}`);
		expect(invoke).not.toHaveBeenCalled();
	});
});
