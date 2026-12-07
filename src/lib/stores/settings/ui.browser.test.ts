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
	it('zooms the page itself, with no webview to ask', () => {
		__setTransportRuntimeForTest('browser');
		expect(() => applyUiScale(1.25)).not.toThrow();
		expect(document.documentElement.style.getPropertyValue('zoom')).toBe('1.25');
		expect(webview.getCurrentWebview).not.toHaveBeenCalled();
	});
});
