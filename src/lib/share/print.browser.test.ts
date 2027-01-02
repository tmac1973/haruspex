import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('#lib/stores/toasts.svelte.ts', () => ({ showToast: vi.fn() }));

import { invoke } from '@tauri-apps/api/core';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { printHtml } from '#lib/share/print.ts';

beforeEach(() => {
	vi.mocked(invoke).mockReset();
	__setTransportRuntimeForTest('browser');
});
afterEach(() => {
	__setTransportRuntimeForTest(null);
	document.querySelectorAll('iframe').forEach((f) => f.remove());
});

describe('print in a browser', () => {
	it('prints the document alone, from a frame that runs no scripts', async () => {
		const print = vi.fn();
		const append = document.body.append.bind(document.body);
		vi.spyOn(document.body, 'append').mockImplementation((...nodes) => {
			append(...nodes);
			const frame = nodes[0] as HTMLIFrameElement;
			frame.contentWindow!.print = print;
			frame.dispatchEvent(new Event('load'));
		});
		await printHtml('Trip', '<p>Go</p><script>alert(1)</script>');
		await printHtml('Trip', '<p>Again</p>');
		expect(print).toHaveBeenCalledTimes(2);
		const frames = document.querySelectorAll('iframe');
		expect(frames).toHaveLength(1);
		expect(frames[0].srcdoc).toContain('<p>Again</p>');
		expect(frames[0].getAttribute('sandbox')).toBe('allow-same-origin allow-modals');
		expect(invoke).not.toHaveBeenCalled();
	});
});
