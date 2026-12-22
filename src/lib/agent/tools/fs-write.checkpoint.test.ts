/**
 * A Code session's file checkpoint learns what a write changed from the
 * tool's result (`changedFiles` in registry/execute.ts). These run the real
 * tools, so rewording a result fails here rather than silently saving nothing.
 */
import { invoke } from '@tauri-apps/api/core';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { preloadToolRegistry } from '#lib/testing/toolRegistry.ts';
import { makeToolContext } from '#lib/testing/toolContext.ts';
import { invokeRouter } from '#lib/testing/invoke.ts';
import type { CodeWriteGuard } from './types';

preloadToolRegistry();

function guard() {
	return {
		acquire: vi.fn(async () => null),
		changed: vi.fn<(paths: string[]) => void>(),
		beforeWrite: vi.fn<(paths: string[]) => Promise<void>>(async () => {}),
		afterWrite: vi.fn<(paths: string[]) => Promise<void>>(async () => {})
	} satisfies CodeWriteGuard;
}

async function run(tool: string, args: Record<string, unknown>, g: CodeWriteGuard) {
	const { executeTool } = await import('#lib/agent/tools/index.ts');
	const ctx = makeToolContext({
		workingDir: '/w',
		codeMode: true,
		codeSessionId: 'sess-1',
		codeWriteGuard: g
	});
	return executeTool(tool, args, ctx);
}

beforeEach(() => {
	vi.mocked(invoke).mockReset();
});

describe("a write's checkpoint", () => {
	it('saves the file fs_edit_text edited', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({ fs_edit_text: { first_changed_line: 3, used_fuzzy: true } })
		);
		const g = guard();
		const out = await run('fs_edit_text', { path: 'src/a.ts', old_str: 'a', new_str: 'b' }, g);
		expect(out.result).toMatch(/^Edited src\/a\.ts/);
		expect(g.changed).toHaveBeenCalledWith(['src/a.ts']);
	});

	it('saves nothing new when fs_edit_text fails', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				fs_edit_text: () => {
					throw new Error('old_str not found');
				}
			})
		);
		const g = guard();
		await run('fs_edit_text', { path: 'src/a.ts', old_str: 'a', new_str: 'b' }, g);
		expect(g.changed).toHaveBeenCalledWith([]);
	});

	it('saves the file fs_write_text wrote', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({ fs_path_exists: false, fs_write_text: undefined })
		);
		const g = guard();
		const out = await run('fs_write_text', { path: 'notes.md', content: '# Notes\n' }, g);
		expect(out.result).toContain('notes.md');
		expect(g.changed).toHaveBeenCalledWith(['notes.md']);
		expect(g.afterWrite).toHaveBeenCalledWith(['notes.md']);
	});
});
