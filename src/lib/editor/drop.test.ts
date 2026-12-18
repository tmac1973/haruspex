import { describe, expect, it, vi } from 'vitest';
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn() }));
import { openDropped, planDrop, refusedMessage, relativeTo, type DropDeps } from './drop';

describe('relativeTo', () => {
	it('takes paths under the folder, with either separator', () => {
		expect(relativeTo('/home/t/game', '/home/t/game/art/knight.glb')).toBe('art/knight.glb');
		expect(relativeTo('/home/t/game/', '/home/t/game/a.txt')).toBe('a.txt');
		expect(relativeTo('C:\\game', 'C:\\game\\art\\imp.png')).toBe('art/imp.png');
		expect(relativeTo('C:\\', 'C:\\imp.png')).toBe('imp.png');
		expect(relativeTo('/', '/imp.png')).toBe('imp.png');
	});

	it('refuses a sibling folder with the same prefix, the folder itself, or no folder', () => {
		expect(relativeTo('/home/t/game', '/home/t/game2/a.txt')).toBeNull();
		expect(relativeTo('/home/t/game', '/home/t/game')).toBeNull();
		expect(relativeTo('', '/a.txt')).toBeNull();
	});
});

describe('planDrop', () => {
	it('opens files under the folder here and groups the rest by folder', () => {
		expect(
			planDrop('/p', ['/p/a.txt', '/q/x.glb', '/p/b/c.png', '/q/y.wav', '/r/z.md', '/p/a.txt'])
		).toEqual({
			here: ['a.txt', 'b/c.png'],
			elsewhere: [
				{ root: '/q', files: ['x.glb', 'y.wav'] },
				{ root: '/r', files: ['z.md'] }
			]
		});
	});
});

describe('refusedMessage', () => {
	it('names each refused file and why', () => {
		expect(
			refusedMessage(['/p/a.txt', '/p/report.pdf', '/p/sub'], [null, 'not text', 'a folder'])
		).toBe("Can't open report.pdf (not text), sub (a folder).");
		expect(refusedMessage(['/p/a.txt'], [null])).toBeNull();
	});
});

function deps(reasons: (string | null)[] | Error): DropDeps & {
	here: string[][];
	elsewhere: [string, string[]][];
	toasts: string[];
} {
	const d = {
		here: [] as string[][],
		elsewhere: [] as [string, string[]][],
		toasts: [] as string[],
		check: async () => {
			if (reasons instanceof Error) throw reasons;
			return reasons;
		},
		openHere: async (files: string[]) => void d.here.push(files),
		openElsewhere: async (root: string, files: string[]) => void d.elsewhere.push([root, files]),
		toast: (m: string) => void d.toasts.push(m)
	};
	return d;
}

describe('openDropped', () => {
	it('opens a tab per file here, sends others to their folder, and says what it refused', async () => {
		const d = deps([null, null, 'not text', null]);
		await openDropped('/p', ['/p/a.glb', '/p/b.txt', '/p/c.pdf', '/q/d.png'], d);
		expect(d.here).toEqual([['a.glb', 'b.txt']]);
		expect(d.elsewhere).toEqual([['/q', ['d.png']]]);
		expect(d.toasts).toEqual(["Can't open c.pdf (not text)."]);
	});

	it('opens nothing and toasts when nothing can open', async () => {
		const d = deps(['a folder']);
		await openDropped('/p', ['/p/sub'], d);
		expect(d.here).toEqual([]);
		expect(d.elsewhere).toEqual([]);
		expect(d.toasts).toEqual(["Can't open sub (a folder)."]);
	});

	it('still opens when the check fails, leaving the tab to say why', async () => {
		const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
		const d = deps(new Error('no ipc'));
		await openDropped('/p', ['/p/a.txt'], d);
		expect(d.here).toEqual([['a.txt']]);
		expect(warn).toHaveBeenCalled();
		warn.mockRestore();
	});
});
