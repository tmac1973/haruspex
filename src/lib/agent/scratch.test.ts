import { afterEach, describe, expect, it } from 'vitest';
import { _setScratchRoot, isScratchPath, scratchDir, scratchPromptLines } from './scratch';

afterEach(() => _setScratchRoot(null));

describe('scratchDir', () => {
	it('is null, and the prompt silent, without a root', () => {
		expect(scratchDir('/home/tim/game')).toBeNull();
		expect(scratchPromptLines('/home/tim/game')).toEqual([]);
	});

	it('names a subfolder after the working directory, stably', () => {
		_setScratchRoot('/c/scratch');
		const a = scratchDir('/home/tim/game');
		expect(a).toMatch(/^\/c\/scratch\/game-[0-9a-f]{8}$/);
		expect(scratchDir('/home/tim/game/')).toBe(a);
		expect(scratchDir('/home/tim/other/game')).not.toBe(a);
		expect(scratchDir(null)).toMatch(/^\/c\/scratch\/session-[0-9a-f]{8}$/);
		expect(scratchDir('/home/tim/my game!')).toMatch(/\/my-game-[0-9a-f]{8}$/);
	});

	it("uses a Windows root's separator", () => {
		_setScratchRoot('C:\\Users\\tim\\AppData\\Local\\com.haruspex.app\\scratch');
		expect(scratchDir('C:\\work\\game')).toMatch(/\\scratch\\game-[0-9a-f]{8}$/);
	});
});

describe('isScratchPath', () => {
	it('takes paths inside a subfolder, and nothing else', () => {
		_setScratchRoot('/c/scratch');
		expect(isScratchPath('/c/scratch/game-1/msg.txt')).toBe(true);
		expect(isScratchPath('/c/scratch/')).toBe(false);
		expect(isScratchPath('/c/scratchy/x')).toBe(false);
		expect(isScratchPath('/c/scratch/game/../../db')).toBe(false);
		expect(isScratchPath('msg.txt')).toBe(false);
		expect(isScratchPath(42)).toBe(false);
	});

	it('compares a Windows path without regard to case or slashes', () => {
		_setScratchRoot('C:\\Cache\\scratch');
		expect(isScratchPath('c:/cache/SCRATCH/game/x.txt')).toBe(true);
	});
});
