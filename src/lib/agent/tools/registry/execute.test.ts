/**
 * Which files a Code session's file checkpoint saves around a write: the
 * files the call names before it runs (`namedFiles`), and the files it
 * changed once it has (`changedFiles`, seen through `CodeWriteGuard`).
 *
 * The tools here are stand-ins registered under the real names, since the
 * rules key on the name. The real tools' results are tied to these rules in
 * their own tests (make-asset*.test.ts, fs-write.checkpoint.test.ts).
 */
import { describe, expect, it, vi, beforeEach } from 'vitest';
import { coerceCallArguments, executeTool, namedFiles } from '#lib/agent/tools/registry/execute.ts';
import { registerTool, registerToolAlias } from '#lib/agent/tools/registry/store.ts';
import type { CodeWriteGuard, ToolContext, ToolExecOutput } from '#lib/agent/tools/types.ts';
import { toolResult } from '#lib/agent/tools/types.ts';
import { makeToolContext } from '#lib/testing/toolContext.ts';

type Run = (args: Record<string, unknown>, ctx: ToolContext) => ToolExecOutput;

const runs = new Map<string, Run>();

function fake(name: string, properties: Record<string, unknown> = {}): void {
	registerTool({
		schema: {
			type: 'function',
			function: {
				name,
				description: name,
				parameters: { type: 'object', properties, required: [] }
			}
		},
		category: 'fs',
		displayLabel: () => name,
		execute: async (args, ctx) => (runs.get(name) ?? (() => toolResult('ok')))(args, ctx)
	});
}

fake('fs_edit_text', { path: { type: 'string' } });
fake('fs_write_text', { path: { type: 'string' } });
fake('fs_move', { from: { type: 'string' }, to: { type: 'string' } });
fake('make_asset', {
	kind: { type: 'string' },
	path: { type: 'string' },
	variants: { type: 'integer' }
});
fake('test_counts', { n: { type: 'integer' }, on: { type: 'boolean' } });
registerToolAlias('test_retired_counts', 'test_counts', (a) => ({ n: a.count }));

function guard() {
	return {
		acquire: vi.fn<() => Promise<string | null>>(async () => null),
		changed: vi.fn<(paths: string[]) => void>(),
		beforeWrite: vi.fn<(paths: string[]) => Promise<void>>(async () => {}),
		afterWrite: vi.fn<(paths: string[]) => Promise<void>>(async () => {})
	} satisfies CodeWriteGuard;
}

function context(g: CodeWriteGuard): ToolContext {
	return makeToolContext({ workingDir: '/w', codeMode: true, codeWriteGuard: g });
}

beforeEach(() => runs.clear());

describe('namedFiles', () => {
	it('takes path, from and to, skipping blanks and non-strings', () => {
		expect(namedFiles('fs_write_text', { path: 'a.txt', content: 'x' })).toEqual(['a.txt']);
		expect(namedFiles('fs_move', { from: 'a.txt', to: 'b/a.txt' })).toEqual(['a.txt', 'b/a.txt']);
		expect(namedFiles('fs_move', { from: '  ', to: 7 })).toEqual([]);
		expect(namedFiles('fs_delete', {})).toEqual([]);
	});

	it('names every file a make_asset texture or transition will write', () => {
		expect(namedFiles('make_asset', { kind: 'texture', path: 'tiles/g.png', variants: 3 })).toEqual(
			['tiles/g.png', 'tiles/g_1.png', 'tiles/g_2.png']
		);
		expect(namedFiles('make_asset', { kind: 'texture', path: 'g.png' })).toEqual(['g.png']);
		expect(namedFiles('make_asset', { kind: 'transition', path: 'tiles/edge.png' })).toEqual([
			'tiles/edge.png',
			'tiles/edge.json'
		]);
		expect(namedFiles('make_asset', { kind: 'sprite', path: 's.png' })).toEqual(['s.png']);
	});

	it('only expands make_asset, not another tool with a kind', () => {
		expect(namedFiles('fs_write_text', { kind: 'texture', path: 'g.png', variants: 3 })).toEqual([
			'g.png'
		]);
	});
});

describe('the files a write reports as changed', () => {
	it("saves an edit's file only when the edit says it was made", async () => {
		const g = guard();
		runs.set('fs_edit_text', () => toolResult('Edited src/a.ts (line 4)'));
		await executeTool('fs_edit_text', { path: 'src/a.ts' }, context(g));
		expect(g.beforeWrite).toHaveBeenCalledWith(['src/a.ts']);
		expect(g.changed).toHaveBeenCalledWith(['src/a.ts']);
		expect(g.afterWrite).toHaveBeenCalledWith(['src/a.ts']);

		const failed = guard();
		runs.set('fs_edit_text', () => toolResult('Error: old_str not found in src/a.ts'));
		await executeTool('fs_edit_text', { path: 'src/a.ts' }, context(failed));
		expect(failed.changed).toHaveBeenCalledWith([]);
		// The file it named is still noted afterwards.
		expect(failed.afterWrite).toHaveBeenCalledWith(['src/a.ts']);
	});

	it('takes a make_asset\'s files from its arguments once it says "Wrote"', async () => {
		const cases: [Record<string, unknown>, string[]][] = [
			[{ kind: 'sprite', path: 's.png' }, ['s.png']],
			[{ kind: 'texture', path: 'g.png', variants: 2 }, ['g.png', 'g_1.png']],
			[{ kind: 'transition', path: 'e.png' }, ['e.png', 'e.json']]
		];
		runs.set('make_asset', () => toolResult('Wrote it.'));
		for (const [args, files] of cases) {
			const g = guard();
			await executeTool('make_asset', args, context(g));
			expect(g.changed).toHaveBeenCalledWith(files);
		}
		const g = guard();
		runs.set('make_asset', () => toolResult('Error: Could not make it: busy'));
		await executeTool('make_asset', { kind: 'sprite', path: 's.png' }, context(g));
		expect(g.changed).toHaveBeenCalledWith([]);
	});

	it('takes any other write from what this turn newly wrote', async () => {
		const g = guard();
		const ctx = context(g);
		ctx.filesWrittenThisTurn.add('old.txt');
		runs.set('fs_write_text', (_a, c) => {
			c.filesWrittenThisTurn.add('old.txt');
			c.filesWrittenThisTurn.add('new.txt');
			return toolResult('Saved.');
		});
		await executeTool('fs_write_text', { path: 'named.txt' }, ctx);
		expect(g.changed).toHaveBeenCalledWith(['new.txt']);
		expect(g.afterWrite).toHaveBeenCalledWith(['named.txt', 'new.txt']);
	});

	it('runs nothing and saves nothing when the folder is refused', async () => {
		const g = guard();
		g.acquire.mockResolvedValue('Another session is writing here.');
		const ran = vi.fn(() => toolResult('Edited a'));
		runs.set('fs_edit_text', ran);
		const out = await executeTool('fs_edit_text', { path: 'a' }, context(g));
		expect(out.result).toContain('Another session is writing here.');
		expect(ran).not.toHaveBeenCalled();
		expect(g.beforeWrite).not.toHaveBeenCalled();
		expect(g.changed).not.toHaveBeenCalled();
	});
});

describe('coerceCallArguments', () => {
	it("coerces toward the tool's schema", () => {
		expect(coerceCallArguments('test_counts', { n: '3', on: 'true' })).toEqual({
			n: 3,
			on: true
		});
	});

	it('follows an alias to the tool it names', () => {
		expect(coerceCallArguments('test_retired_counts', { count: '5' })).toEqual({ n: 5 });
	});

	it('passes an unknown tool through as it is', () => {
		const args = { n: '3' };
		expect(coerceCallArguments('test_no_such_tool', args)).toBe(args);
	});
});
