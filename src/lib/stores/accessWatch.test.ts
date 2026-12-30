import { expect, it, vi } from 'vitest';

const refreshSessionRole = vi.hoisted(() => vi.fn(async () => {}));
vi.mock('#lib/stores/sessionRole.svelte.ts', () => ({ refreshSessionRole }));

import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import { watchAccessChanges } from './accessWatch.ts';

it('asks again on accessChanged, and only then', () => {
	const stop = watchAccessChanges();
	__emitCoreEventForTest({ type: 'memoryChanged' });
	expect(refreshSessionRole).not.toHaveBeenCalled();
	__emitCoreEventForTest({ type: 'accessChanged' });
	expect(refreshSessionRole).toHaveBeenCalledTimes(1);
	stop();
	__emitCoreEventForTest({ type: 'accessChanged' });
	expect(refreshSessionRole).toHaveBeenCalledTimes(1);
});
