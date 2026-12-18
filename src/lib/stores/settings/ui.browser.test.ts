import { afterEach, describe, expect, it, vi } from 'vitest';

const webview = vi.hoisted(() => ({
	getCurrentWebview: vi.fn(() => {
		throw new TypeError("Cannot read properties of undefined (reading 'metadata')");
	})
}));
vi.mock('@tauri-apps/api/webview', () => webview);

import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { applyUiScale } from './ui';

afterEach(() => {
	__setTransportRuntimeForTest(null);
	document.documentElement.style.removeProperty('zoom');
});

describe('zoom in a browser', () => {
	it('leaves zoom to the browser, with no webview to ask', () => {
		__setTransportRuntimeForTest('browser');
		document.documentElement.style.setProperty('zoom', '1.25');
		expect(() => applyUiScale(1.25)).not.toThrow();
		// CSS zoom on the root scales 100dvh too, and pushes the chat box off screen.
		expect(document.documentElement.style.getPropertyValue('zoom')).toBe('');
		expect(webview.getCurrentWebview).not.toHaveBeenCalled();
	});
});
