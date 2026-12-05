import { describe, expect, it } from 'vitest';

describe('check3d-runner entry', () => {
	it('puts the runner on window and says it is ready', async () => {
		await import('#lib/sandbox/check3dRunnerEntry.ts');
		expect(window.__hxCheck3dReady).toBe(true);
		expect(typeof window.__hxJudgeModel).toBe('function');
		expect(typeof window.__hxCheck3d).toBe('function');
		const reply = await window.__hxCheck3d!({}, { cwd: null, canSee: false });
		expect(reply).toHaveProperty('error');
	});
});
