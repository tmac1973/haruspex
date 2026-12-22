import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);

import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { initTasks } from './store.svelte';

afterEach(() => __setTransportRuntimeForTest(null));

describe('background tasks in a browser', () => {
	it('are left to the computer Haruspex runs on', async () => {
		__setTransportRuntimeForTest('browser');
		await expect(initTasks()).resolves.toBeUndefined();
		expect(listen).not.toHaveBeenCalled();
		expect(invoke).not.toHaveBeenCalled();
	});
});
