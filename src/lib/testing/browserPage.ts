/**
 * A page in a browser, for tests: the web API it calls answers from `routes`,
 * and its event stream is open. Not shipped: only test files import this.
 */
import { vi } from 'vitest';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { startCoreEventBridge } from '#lib/stores/coreEventBridge.svelte.ts';
import { invokeRouter, type InvokeRoute } from '#lib/testing/invoke.ts';

export interface BrowserPage {
	/** The arguments of each call the page made to `cmd`. */
	callsOf: (cmd: string) => Record<string, unknown>[];
	/** The page is closed: the test's window is the desktop's again. */
	close: () => void;
}

export function openBrowserPage(routes: Record<string, InvokeRoute>): BrowserPage {
	const calls: { cmd: string; args: Record<string, unknown> }[] = [];
	const answer = invokeRouter(routes);
	__setTransportRuntimeForTest('browser');
	vi.stubGlobal('fetch', async (path: string, init: RequestInit) => {
		const cmd = path.split('/').at(-1)!;
		const args = JSON.parse(String(init.body)) as Record<string, unknown>;
		calls.push({ cmd, args });
		return Response.json((await answer(cmd, args)) ?? null);
	});
	vi.stubGlobal(
		'EventSource',
		class {
			addEventListener(type: string, heard: () => void) {
				if (type === 'ready') queueMicrotask(heard);
			}
			close() {}
		}
	);
	void startCoreEventBridge();
	return {
		callsOf: (cmd) => calls.filter((c) => c.cmd === cmd).map((c) => c.args),
		close: () => {
			__setTransportRuntimeForTest(null);
			vi.unstubAllGlobals();
		}
	};
}
