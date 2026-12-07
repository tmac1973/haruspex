import { afterEach, describe, expect, it, vi } from 'vitest';

const m = vi.hoisted(() => ({
	toast: vi.fn(),
	webview: vi.fn(() => {
		throw new TypeError("Cannot read properties of undefined (reading 'metadata')");
	}),
	toDataUrl: vi.fn(async (f: File) => `data:image/jpeg;base64,${f.name}`)
}));
vi.mock('@tauri-apps/api/webview', () => ({ getCurrentWebview: m.webview }));
vi.mock('#lib/stores/toasts.svelte.ts', () => ({ showToast: m.toast }));
vi.mock('#lib/utils/image.ts', () => ({ imageFileToDataUrl: m.toDataUrl }));

import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { imageDropTarget } from './imageDrop.ts';

afterEach(() => {
	__setTransportRuntimeForTest(null);
	vi.clearAllMocks();
});

function dropEvent(files: File[]): Event {
	const e = new Event('drop', { bubbles: true, cancelable: true });
	const dt = { types: ['Files'], files };
	Object.defineProperty(e, 'dataTransfer', { value: dt });
	return e;
}

describe('dropping on a composer in a browser', () => {
	it('reads the images in the page and turns audio away', async () => {
		__setTransportRuntimeForTest('browser');
		const onImages = vi.fn();
		const onDragChange = vi.fn();
		const el = document.createElement('div');
		const action = imageDropTarget(el, { onImages, onDragChange });
		const e = dropEvent([
			new File(['x'], 'cat.png', { type: 'image/png' }),
			new File(['y'], 'voice.wav', { type: 'audio/wav' })
		]);
		el.dispatchEvent(e);
		expect(e.defaultPrevented).toBe(true);
		await vi.waitFor(() => expect(onImages).toHaveBeenCalled());
		expect(onImages).toHaveBeenCalledWith(['data:image/jpeg;base64,cat.png']);
		expect(m.toast).toHaveBeenCalledWith('Attach audio on the computer Haruspex runs on.');
		expect(onDragChange).toHaveBeenLastCalledWith(false);
		expect(m.webview).not.toHaveBeenCalled();
		action.destroy();
	});
});
