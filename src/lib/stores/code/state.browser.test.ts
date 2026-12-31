import { afterEach, beforeEach, expect, it, vi } from 'vitest';

const listen = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/event', () => ({ listen }));

import type { CodeSessionRecord } from '#lib/code/db.ts';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { CodeSession } from '#lib/stores/code.svelte.ts';

const origFetch = globalThis.fetch;
let asked: { cmd: string; args: unknown }[] = [];

beforeEach(() => {
	asked = [];
	__setTransportRuntimeForTest('browser');
	globalThis.fetch = vi.fn(async (url: string, init?: RequestInit) => {
		const cmd = url.replace('/api/v1/rpc/', '');
		asked.push({ cmd, args: JSON.parse(String(init?.body ?? 'null')) });
		return new Response(
			cmd === 'code_session_read_file'
				? JSON.stringify({ path: 'a.txt', content: 'one', truncated: false })
				: 'null'
		);
	}) as unknown as typeof fetch;
});

afterEach(() => {
	globalThis.fetch = origFetch;
	__setTransportRuntimeForTest(null);
});

const record = {
	id: 's1',
	root: '/p',
	title: 'One',
	thread: '',
	updated_at: 1,
	backend: null,
	reasoning_effort: null,
	helpers: null,
	helperConfig: null,
	mcpServers: null
} as unknown as CodeSessionRecord;

it('reads its files through the host, and offers nothing only a window has', async () => {
	const session = new CodeSession(record);
	expect(session.capabilities).toMatchObject({
		openInEditor: false,
		detachWindow: false,
		git: true,
		previewWindow: true
	});
	expect(await session.readFile?.('a.txt')).toMatchObject({ content: 'one' });
	expect(asked).toContainEqual({
		cmd: 'code_session_read_file',
		args: { sessionId: 's1', path: 'a.txt' }
	});
	await session.files?.list('src', true);
	expect(asked).toContainEqual({
		cmd: 'code_session_list_files',
		args: { sessionId: 's1', path: 'src', showHidden: true }
	});
	expect(session.files?.downloadUrl('src/a b&c.txt')).toBe(
		'/api/v1/code-session/s1/download?path=src%2Fa%20b%26c.txt'
	);
	// Tauri's own events: a browser has none to listen for.
	expect(listen).not.toHaveBeenCalled();
	await session.dispose();
});

it('opens its files in the editor in the window', async () => {
	__setTransportRuntimeForTest('tauri');
	listen.mockResolvedValue(() => {});
	const session = new CodeSession(record);
	expect(session.readFile).toBeUndefined();
	expect(session.files).toBeUndefined();
	expect(session.capabilities.openInEditor).toBe(true);
	expect(listen.mock.calls.map(([name]) => name as string)).toEqual(
		expect.arrayContaining(['code-pr-pending', 'code://bg-watch'])
	);
	await session.dispose();
});
