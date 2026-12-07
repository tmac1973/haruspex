import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);
const events = vi.hoisted(() => ({ listen: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => events);

import { invoke } from '@tauri-apps/api/core';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { initTasks } from './store.svelte';

afterEach(() => __setTransportRuntimeForTest(null));

describe('background tasks in a browser', () => {
	it('are left to the computer Haruspex runs on', async () => {
		__setTransportRuntimeForTest('browser');
		await expect(initTasks()).resolves.toBeUndefined();
		expect(events.listen).not.toHaveBeenCalled();
		expect(invoke).not.toHaveBeenCalled();
	});
});
