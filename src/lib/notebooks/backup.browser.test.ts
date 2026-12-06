import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);
const dialog = vi.hoisted(() => ({ open: vi.fn(), save: vi.fn() }));
vi.mock('@tauri-apps/plugin-dialog', () => dialog);
const up = vi.hoisted(() => ({ pickBrowserFiles: vi.fn(), stageFile: vi.fn() }));
vi.mock('#lib/ipc/upload.ts', () => up);
const dl = vi.hoisted(() => ({ downloadUrl: vi.fn() }));
vi.mock('#lib/utils/download.ts', async (orig) => ({
	...(await orig<typeof import('#lib/utils/download.ts')>()),
	...dl
}));

import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { backUpNotebooks, pickBackup, restoreBackup } from './backup';

/** Core's `/api/v1/rpc/{cmd}`: answers each command from `replies`. */
function stubRpc(replies: Record<string, unknown>) {
	const calls: { cmd: string; args: unknown }[] = [];
	vi.stubGlobal(
		'fetch',
		vi.fn(async (url: string, init: RequestInit) => {
			const cmd = decodeURIComponent(url.split('/').pop() ?? '');
			calls.push({ cmd, args: JSON.parse(String(init.body)) });
			return new Response(JSON.stringify(replies[cmd] ?? null), { status: 200 });
		})
	);
	return calls;
}

const counts = { notebooks: 2, cards: 5, files: 1 };
const info = { created_at: 0, counts, already_here: 0 };

afterEach(() => {
	__setTransportRuntimeForTest(null);
	vi.unstubAllGlobals();
	vi.clearAllMocks();
});

describe('notebook backups in a browser', () => {
	it('backs up on the computer Haruspex runs on and downloads the file', async () => {
		__setTransportRuntimeForTest('browser');
		const calls = stubRpc({ notebook_backup_stage: { id: 'abc.zip', counts } });
		await expect(backUpNotebooks()).resolves.toEqual(counts);
		expect(calls.map((c) => c.cmd)).toEqual(['notebook_backup_stage']);
		expect(dialog.save).not.toHaveBeenCalled();
		const [url, name] = dl.downloadUrl.mock.calls[0] as [string, string];
		expect(url).toBe('/api/v1/media/staged/abc.zip');
		expect(name).toMatch(/^haruspex-notebooks-\d{4}-\d{2}-\d{2}\.zip$/);
	});

	it('uploads the picked backup, reads it, and restores from the upload', async () => {
		__setTransportRuntimeForTest('browser');
		const file = new File([new Uint8Array([0x50, 0x4b])], 'old.zip');
		up.pickBrowserFiles.mockResolvedValue([file]);
		up.stageFile.mockResolvedValue('up-1.zip');
		const calls = stubRpc({
			notebook_backup_inspect_upload: info,
			notebook_backup_restore_upload: { counts: {}, missing_files: 0, saved_before: null }
		});
		const picked = await pickBackup();
		expect(up.stageFile).toHaveBeenCalledWith(file);
		expect(picked).toEqual({ upload: 'up-1.zip', info });
		await restoreBackup(picked!, 'add');
		expect(calls).toEqual([
			{ cmd: 'notebook_backup_inspect_upload', args: { upload: 'up-1.zip' } },
			{ cmd: 'notebook_backup_restore_upload', args: { upload: 'up-1.zip', mode: 'add' } }
		]);
		expect(dialog.open).not.toHaveBeenCalled();
	});

	it('does nothing when the pick is cancelled', async () => {
		__setTransportRuntimeForTest('browser');
		up.pickBrowserFiles.mockResolvedValue([]);
		const calls = stubRpc({});
		await expect(pickBackup()).resolves.toBeNull();
		expect(up.stageFile).not.toHaveBeenCalled();
		expect(calls).toEqual([]);
	});
});
