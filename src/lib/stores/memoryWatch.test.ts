import { describe, expect, it, vi } from 'vitest';

const noteMemoryChanged = vi.hoisted(() => vi.fn());
vi.mock('#lib/stores/memory.svelte.ts', () => ({ noteMemoryChanged }));

import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import { watchCoreMemoryChanges } from './memoryWatch';

describe('watchCoreMemoryChanges', () => {
	it('tells the store on memoryChanged, and only then', () => {
		const stop = watchCoreMemoryChanges();
		__emitCoreEventForTest({ type: 'settingsChanged', section: 'ui' });
		expect(noteMemoryChanged).not.toHaveBeenCalled();
		__emitCoreEventForTest({ type: 'memoryChanged' });
		expect(noteMemoryChanged).toHaveBeenCalledTimes(1);
		stop();
		__emitCoreEventForTest({ type: 'memoryChanged' });
		expect(noteMemoryChanged).toHaveBeenCalledTimes(1);
	});
});
