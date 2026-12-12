import { invoke } from '@tauri-apps/api/core';
import { describe, it, expect, vi, beforeEach } from 'vitest';

const mocks = vi.hoisted(() => ({
	isAutoApproveActive: vi.fn(() => true),
	askFileConflict: vi.fn()
}));

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);
vi.mock('#lib/stores/approvalOverride.ts', () => ({
	isAutoApproveActive: mocks.isAutoApproveActive
}));

vi.mock('#lib/stores/fileConflict.svelte.ts', () => ({
	askFileConflict: mocks.askFileConflict
}));

import { resolveWritePathInteractive } from './fs-write';
import { invokeRouter, unexpectedInvoke } from '#lib/testing/invoke.ts';

beforeEach(() => {
	vi.mocked(invoke).mockReset();
	mocks.isAutoApproveActive.mockReturnValue(true);
});

/** Pretend every path already exists on disk unless told otherwise. */
function existsReturns(exists: boolean) {
	vi.mocked(invoke).mockImplementation(invokeRouter({ fs_path_exists: exists }, unexpectedInvoke));
}

describe('repeat-write guard', () => {
	it('allows the first write to a path', async () => {
		existsReturns(false);
		const written = new Set<string>();
		const r = await resolveWritePathInteractive('/w', 'plan/phase-02.md', written);
		expect(r.kind).toBe('ok');
	});

	it('refuses a second write to the same path in one turn', async () => {
		// The prefix-loss route: chunked writes used to short-circuit to
		// overwrite:true and each report "Wrote:", leaving only the last chunk.
		existsReturns(false);
		const written = new Set<string>(['plan/phase-02.md']);
		const r = await resolveWritePathInteractive('/w', 'plan/phase-02.md', written);
		expect(r.kind).toBe('rejected');
		if (r.kind === 'rejected') {
			// The model has to be told what to do instead, or it just retries.
			expect(r.message).toContain('fs_edit_text');
			expect(r.message).toContain('whole in one call');
			expect(r.message).toContain('plan/phase-02.md');
		}
	});

	it('sends a repeat binary write to a new name, not to fs_edit_text', async () => {
		// fs_edit_text can't change a spreadsheet, document, deck or download.
		const written = new Set<string>(['data/planets.ods', 'notes']);
		const r = await resolveWritePathInteractive('/w', 'data/planets.ods', written, {
			editable: false
		});
		expect(r.kind).toBe('rejected');
		if (r.kind !== 'rejected') return;
		expect(r.message).not.toContain('fs_edit_text');
		expect(r.message).toContain('"data/planets-2.ods"');
		const bare = await resolveWritePathInteractive('/w', 'notes', written, { editable: false });
		expect(bare.kind).toBe('rejected');
		if (bare.kind === 'rejected') expect(bare.message).toContain('"notes-2"');
	});

	it('refuses without consulting the filesystem', async () => {
		// The guard must not depend on disk state — the point is that the file
		// DOES exist, because we just wrote it.
		existsReturns(true);
		const written = new Set<string>(['a.md']);
		await resolveWritePathInteractive('/w', 'a.md', written);
		expect(invoke).not.toHaveBeenCalled();
	});

	it('allows writes to two different paths in the same turn', async () => {
		existsReturns(false);
		const written = new Set<string>(['plan/phase-01.md']);
		const r = await resolveWritePathInteractive('/w', 'plan/phase-02.md', written);
		expect(r.kind).toBe('ok');
	});

	it('allows a repeat write in a later turn', async () => {
		// filesWrittenThisTurn is per-turn state; a fresh set is a fresh turn.
		existsReturns(true);
		const r = await resolveWritePathInteractive('/w', 'plan/phase-02.md', new Set<string>(), {
			askBeforeOverwrite: false
		});
		expect(r.kind).toBe('ok');
		if (r.kind === 'ok') expect(r.overwrite).toBe(true);
	});

	it('still overwrites a pre-existing file not written this turn', async () => {
		// A job's ordinary writes still overwrite (its write options say so):
		// the defect was the silent REPEAT, not overwriting as such.
		existsReturns(true);
		const r = await resolveWritePathInteractive('/w', 'existing.md', new Set<string>(), {
			askBeforeOverwrite: false
		});
		expect(r.kind).toBe('ok');
		if (r.kind === 'ok') {
			expect(r.overwrite).toBe(true);
			expect(r.finalPath).toBe('existing.md');
		}
	});
});

describe('an existing file, with someone at the keyboard', () => {
	beforeEach(() => {
		mocks.isAutoApproveActive.mockReturnValue(false);
		mocks.askFileConflict.mockReset();
	});

	function disk(opts: { available?: string | Error }) {
		vi.mocked(invoke).mockImplementation(
			invokeRouter(
				{
					fs_path_exists: true,
					fs_find_available_path: () => {
						if (opts.available instanceof Error) throw opts.available;
						return opts.available;
					}
				},
				unexpectedInvoke
			)
		);
	}

	it('overwrites only when the user says so', async () => {
		disk({});
		mocks.askFileConflict.mockResolvedValue('overwrite');
		const r = await resolveWritePathInteractive('/w', 'a.md', new Set());
		expect(r).toEqual({ kind: 'ok', finalPath: 'a.md', overwrite: true });
	});

	it('gives the turn’s slot back before it asks', async () => {
		disk({});
		const order: string[] = [];
		mocks.askFileConflict.mockImplementation(async () => {
			order.push('ask');
			return 'overwrite';
		});
		await resolveWritePathInteractive('/w', 'a.md', new Set(), {
			releaseSlot: () => order.push('release')
		});
		expect(order).toEqual(['release', 'ask']);
	});

	it('stops when the user cancels', async () => {
		disk({});
		mocks.askFileConflict.mockResolvedValue('cancel');
		const r = await resolveWritePathInteractive('/w', 'a.md', new Set());
		expect(r.kind).toBe('canceled');
	});

	it('writes beside the existing file when the user keeps both', async () => {
		disk({ available: 'a (1).md' });
		mocks.askFileConflict.mockResolvedValue('counter');
		const r = await resolveWritePathInteractive('/w', 'a.md', new Set());
		expect(r).toEqual({ kind: 'ok', finalPath: 'a (1).md', overwrite: false, keptBoth: 'a.md' });
	});

	it('never overwrites a file the user chose to keep, even when no free name is found', async () => {
		disk({ available: new Error('directory is read-only') });
		mocks.askFileConflict.mockResolvedValue('counter');
		const r = await resolveWritePathInteractive('/w', 'a.md', new Set());
		expect(r.kind).toBe('rejected');
		if (r.kind === 'rejected') expect(r.message).toContain('left alone');
	});

	it('does not ask when the file does not exist', async () => {
		vi.mocked(invoke).mockResolvedValue(false);
		const r = await resolveWritePathInteractive('/w', 'new.md', new Set());
		expect(r).toEqual({ kind: 'ok', finalPath: 'new.md', overwrite: false });
		expect(mocks.askFileConflict).not.toHaveBeenCalled();
	});
});

describe('a Code session overwriting a file', () => {
	it('overwrites without asking, even with someone at the keyboard', async () => {
		mocks.isAutoApproveActive.mockReturnValue(false);
		mocks.askFileConflict.mockReset();
		existsReturns(true);
		const r = await resolveWritePathInteractive('/w', 'src/game.js', new Set<string>(), {
			askBeforeOverwrite: false
		});
		expect(r).toEqual({ kind: 'ok', finalPath: 'src/game.js', overwrite: true });
		expect(mocks.askFileConflict).not.toHaveBeenCalled();
	});

	it('still refuses a second write to the same file in one turn', async () => {
		mocks.isAutoApproveActive.mockReturnValue(false);
		existsReturns(true);
		const r = await resolveWritePathInteractive('/w', 'src/game.js', new Set(['src/game.js']), {
			askBeforeOverwrite: false
		});
		expect(r.kind).toBe('rejected');
	});
});
